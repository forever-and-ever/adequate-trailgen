mod canvas;
mod editor;
mod inspector;

use editor::EditorForge;

#[cfg(feature = "egui-test")]
use crate::civic_area::CivicRowState;
use crate::{
    chrome,
    civic_area::{CivicAreas, CivicKey},
    commands::{self, Context as CommandContext, Edict},
    configuration::{BasePace, Configuration},
    export::{ExportEvent, ExportForge, ExportJob, suggested_filename},
    gallery::{self, TrailSort},
    library::{Library, SavedTrail, TrailId, Trailhead, TrailheadTarget, validate_trail_name},
    live_area::{RegionDraft, RegionHandles},
    map::{self, Atlas, ENVELOPE},
    map_source,
    parking::ParkingAtlas,
    portfolio::{CandidatePortfolio, CandidateWarmth},
    profile::ElevationProfile,
    project::{Project, SearchEvent, SearchForge, SearchHandle, SearchRequest},
    relief::Relief,
    search_boundary::BoundaryDraft,
    session_state::{ManualDraft, SessionState},
    sheet::TrailSheet,
    trail_data::{Event as TrailDataEvent, Mutation as TrailDataMutation, TrailData},
};
use anyhow::{Context as _, Result};
use brass_poolrooms::water::{Frame as WaterFrame, Surface, Wetness};
use crossbeam_channel::{Receiver, Sender, bounded};
use eternalist_apps::{
    Inspector, LivingWait, NativeWake, ScribeOutcome, SettledScribe,
    command_guide::{CommandGuide, GuideGroup},
    commands::{CommandDispatch, CommandStatus},
    configuration::ConfigurationLedger,
    panel_navigation::PanelNavigator,
    responsiveness::{Drain, DrainBudget},
    settings::SettingsSheet,
};
use eternalist_cartography::{Basemap, Camera, CartographicClock, Frame, ScaleBar, Supply};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
#[cfg(feature = "egui-test")]
use trailgen_contract::BoundaryPhase;
use trailgen_contract::Target;
#[cfg(feature = "egui-test")]
use trailgen_contract::TargetClass;
use trailgen_core::{
    Coord, EdgeDisposition, EdgeEdicts, EdgeIndex, LoopConstraints, RouteMetrics, RouteShape,
    SearchParams, SearchProgress, SearchStage, SolverKind, SupportPoint, Trail, TrailRealization,
    TrailStanding, WalkGraph, WalkRealmIndex,
};
use trailgen_data::SurveyRegion;

const PROFILE_HEIGHT: f32 = 178.0;
const RESULTS_HEIGHT: f32 = 190.0;
const STATE_SETTLE: Duration = Duration::from_millis(400);
const SEARCH_SETTLE: Duration = Duration::from_millis(350);
const EVENT_DRAIN: DrainBudget = DrainBudget::new(64, Duration::from_millis(3));
const PROJECTION_EVENT_CAPACITY: usize = 16;
const CANDIDATE_COUNT: usize = 12;
const TRAILHEAD_SNAP_M: f64 = 500.0;
const UNDO_DEPTH: usize = 128;
const SHAPES: [(RouteShape, &str); 3] = [
    (RouteShape::Loop, "LOOP"),
    (RouteShape::OutAndBack, "OUT + BACK"),
    (RouteShape::Open, "POINT TO POINT"),
];

pub struct TrailApp {
    root: PathBuf,
    name: String,
    sinew: Option<Sinew>,
    editor_serial: u64,
    defaults: LoopConstraints,
    params: SearchParams,
    solver: SolverKind,
    library: Library,
    state_scribe: SettledScribe<DurableState>,
    pending_state: Option<(u64, DurableState)>,
    dirty_state: DirtyState,
    saved_projections: BTreeMap<TrailId, Option<SavedProjection>>,
    projection_forge: ProjectionForge,
    export_forge: ExportForge,
    last_exported: Option<TrailId>,
    exporting: Option<String>,
    hovered_saved: Option<TrailId>,
    latched_saved: Vec<TrailId>,
    rename: Option<RenameDraft>,
    candidates: Option<CandidatePortfolio>,
    results_open: bool,
    edicts: EdgeEdicts,
    edict_history: UndoLog<EdgeEdicts>,
    search_due: Option<Instant>,
    view: WorkbenchView,
    panel_activation: Option<InspectorPanel>,
    delete_confirmation: Option<TrailId>,
    sort: TrailSort,
    trail_coloring: map::TrailColoring,
    viewport: Camera,
    map_probe: Option<Coord>,
    cartography: CartographicClock,
    scale_bar: ScaleBar,
    focus_frame: FocusFrame,
    fit: Fit,
    serial: u64,
    forge_phase: ForgePhase,
    trailhead_posture: TrailheadPosture,
    trailhead_drag: Option<TrailheadDrag>,
    vector: Option<Basemap>,
    parking: ParkingAtlas,
    parking_revision: u64,
    relief: Relief,
    regions: Vec<SurveyRegion>,
    region_names: BTreeMap<String, String>,
    civic: CivicAreas,
    area_rename: Option<AreaRenameDraft>,
    corpus: Option<CorpusTask>,
    region_draft: RegionDraft,
    area_handles: RegionHandles,
    guide: CommandGuide,
    panels: PanelNavigator,
    boundary_draft: BoundaryDraft,
    offline: bool,
    panel_folds: BTreeMap<String, bool>,
    inspector_scroll: f32,
    observed_session_state: SessionState,
    base_pace: BasePace,
    pending_base_pace: Option<BasePace>,
    water: Surface,
    living_wait: LivingWait,
    status: String,
    trail_data_status: Option<String>,
    profile_cursor: ProfileCursor,
    map_rect: egui::Rect,
    map_regime: MapRegime,
    workspace_signal: Option<Action>,
}

#[derive(Clone)]
struct DurableState {
    library: Option<Library>,
    session_state: Option<SessionState>,
}

#[derive(Clone, Copy, Default)]
struct DirtyState {
    library: bool,
    session_state: bool,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum TrailheadPosture {
    #[default]
    Concealed,
    Revealed,
    Placing,
}

impl TrailheadPosture {
    const fn revealed(self) -> bool {
        !matches!(self, Self::Concealed)
    }

    const fn placing(self) -> bool {
        matches!(self, Self::Placing)
    }

    const fn disarm(self) -> Self {
        if self.placing() { Self::Revealed } else { self }
    }
}

impl DurableState {
    fn save(self, root: &Path, session_state_path: &Path) -> Result<()> {
        let mut faults = Vec::new();
        if let Some(library) = self.library
            && let Err(error) = library.save(root)
        {
            faults.push(format!("trail library: {error:#}"));
        }
        if let Some(session_state) = self.session_state
            && let Err(error) = session_state.save(session_state_path)
        {
            faults.push(format!("window state: {error:#}"));
        }
        if faults.is_empty() {
            Ok(())
        } else {
            Err(anyhow::anyhow!(faults.join("; ")))
        }
    }
}

fn raise_state_scribe(
    ctx: &egui::Context,
    root: &Path,
    session_state_path: PathBuf,
) -> Result<SettledScribe<DurableState>> {
    let root = root.to_owned();
    SettledScribe::spawn(
        "trailgen-state-region_draft",
        ctx,
        STATE_SETTLE,
        move |state: DurableState| state.save(&root, &session_state_path),
    )
}

// Undo and autosave must see the prior design until a return path exists.
struct PendingClosure {
    before: TrailSketch,
    fault: Option<EditorFault>,
    retry: bool,
}

struct TrailEditor {
    name: String,
    name_draft: Option<EditorNameDraft>,
    origin: EditorOrigin,
    return_to: EditorReturn,
    shape: RouteShape,
    support_points: Vec<SupportPoint>,
    coordinate_callouts: Vec<bool>,
    realization: Option<TrailRealization>,
    realizing: Option<u64>,
    closing: Option<PendingClosure>,
    profile: Option<ElevationProfile>,
    fault: Option<EditorFault>,
    notice: Option<String>,
    history: UndoLog<TrailSketch>,
    drag: Option<PinDrag>,
}

#[derive(Clone)]
struct EditorFault {
    message: String,
    support_slot: Option<usize>,
}

struct EditorNameDraft {
    text: String,
    seize_focus: bool,
}

enum WorkbenchView {
    Browse,
    Focus(Focus),
    Edit(Box<TrailEditor>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InspectorPanel {
    TrailDetails,
}

impl InspectorPanel {
    const fn salt(self) -> &'static str {
        match self {
            Self::TrailDetails => "trail-details",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MapRegime {
    Browse,
    Focus,
    Edit,
}

impl WorkbenchView {
    const fn map_regime(&self) -> MapRegime {
        match self {
            Self::Browse => MapRegime::Browse,
            Self::Focus(_) => MapRegime::Focus,
            Self::Edit(_) => MapRegime::Edit,
        }
    }

    const fn editor(&self) -> Option<&TrailEditor> {
        match self {
            Self::Edit(editor) => Some(editor),
            Self::Browse | Self::Focus(_) => None,
        }
    }

    const fn editor_mut(&mut self) -> Option<&mut TrailEditor> {
        match self {
            Self::Edit(editor) => Some(editor),
            Self::Browse | Self::Focus(_) => None,
        }
    }

    const fn focus(&self) -> Option<&Focus> {
        match self {
            Self::Focus(focus) => Some(focus),
            Self::Browse | Self::Edit(_) => None,
        }
    }

    const fn is_editing(&self) -> bool {
        matches!(self, Self::Edit(_))
    }
}

struct EditorReturn {
    focus: Option<Focus>,
    viewport: Camera,
}

#[derive(Clone, PartialEq)]
struct TrailSketch {
    shape: RouteShape,
    support_points: Vec<SupportPoint>,
}

struct UndoLog<T> {
    past: VecDeque<T>,
    future: VecDeque<T>,
}

impl<T> Default for UndoLog<T> {
    fn default() -> Self {
        Self {
            past: VecDeque::new(),
            future: VecDeque::new(),
        }
    }
}

impl<T> UndoLog<T> {
    fn push(stack: &mut VecDeque<T>, state: T) {
        if stack.len() == UNDO_DEPTH {
            let _oldest = stack.pop_front();
        }
        stack.push_back(state);
    }

    fn commit(&mut self, before: T) {
        Self::push(&mut self.past, before);
        self.future.clear();
    }

    fn undo(&mut self, current: T) -> Option<T> {
        let target = self.past.pop_back()?;
        Self::push(&mut self.future, current);
        Some(target)
    }

    fn redo(&mut self, current: T) -> Option<T> {
        let target = self.future.pop_back()?;
        Self::push(&mut self.past, current);
        Some(target)
    }

    fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    #[cfg(feature = "egui-test")]
    fn redo_depth(&self) -> usize {
        self.future.len()
    }

    fn clear(&mut self) {
        self.past.clear();
        self.future.clear();
    }
}

struct RenameDraft {
    trail: TrailId,
    text: String,
    seize_focus: bool,
}

struct AreaRenameDraft {
    region: String,
    text: String,
    seize_focus: bool,
}

struct SavedProjection {
    miniature: gallery::TrailPreview,
    profile: Option<ElevationProfile>,
    overlay: map::RouteOverlay,
}

impl SavedProjection {
    fn forge(trail: &SavedTrail) -> Self {
        Self {
            miniature: gallery::TrailPreview::saved(trail),
            profile: ElevationProfile::forge_saved(trail),
            overlay: map::RouteOverlay::saved(trail),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ProfileOwner {
    Candidate(usize),
    Saved(TrailId),
    Editor,
}

#[derive(Default)]
struct ProfileCursor {
    owner: Option<ProfileOwner>,
    locked_m: Option<f64>,
    marker: Option<Coord>,
}

impl ProfileCursor {
    fn bind(&mut self, owner: Option<ProfileOwner>) {
        if self.owner != owner {
            self.owner = owner;
            self.locked_m = None;
        }
    }

    fn resolve(&mut self, hovered_m: Option<f64>, lock: bool, release: bool) -> Option<f64> {
        if release {
            self.locked_m = None;
        } else if lock && hovered_m.is_some() {
            self.locked_m = hovered_m;
        }
        self.locked_m.or(hovered_m)
    }
}

struct PinDrag {
    slot: usize,
    before: TrailSketch,
    grab: egui::Vec2,
}

struct TrailheadDrag {
    origin: Coord,
    preview: Coord,
    grab: egui::Vec2,
}

#[derive(Clone)]
enum EditorOrigin {
    New,
    Candidate,
    Saved(TrailId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Focus {
    Candidate { identity: usize },
    Saved(TrailId),
}

enum EditorNameAction {
    Begin(egui::Rect),
    Commit,
    Cancel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct FocusFrame {
    return_to: Option<Camera>,
}

impl FocusFrame {
    fn push(&mut self, viewport: Camera) {
        let _ = self.return_to.get_or_insert(viewport);
    }

    const fn pop(&mut self) -> Option<Camera> {
        self.return_to.take()
    }

    fn base(self, viewport: Camera) -> Camera {
        self.return_to.unwrap_or(viewport)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
enum Fit {
    #[default]
    Graph,
    Regions,
    Candidate {
        identity: usize,
    },
    Saved(TrailId),
    Civic(CivicKey),
    None,
}

#[derive(Debug, Default)]
enum ForgePhase {
    #[default]
    Idle,
    Striking {
        serial: u64,
        handle: SearchHandle,
        progress: SearchProgress,
        stopping: bool,
    },
}

impl ForgePhase {
    const fn active(&self) -> bool {
        matches!(self, Self::Striking { .. })
    }

    const fn serial(&self) -> Option<u64> {
        match self {
            Self::Idle => None,
            Self::Striking { serial, .. } => Some(*serial),
        }
    }

    const fn progress(&self) -> Option<SearchProgress> {
        match self {
            Self::Idle => None,
            Self::Striking { progress, .. } => Some(*progress),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Projects,
    Reload,
}

struct Sinew {
    graph: Arc<WalkGraph>,
    edge_index: Arc<EdgeIndex>,
    finder_index: Arc<WalkRealmIndex>,
    forge: SearchForge,
    editor_forge: EditorForge,
    atlas: Atlas,
}

impl Sinew {
    fn snap_support(&self, requested: Coord) -> Option<SupportPoint> {
        let projection = self.edge_index.project(&self.graph, requested)?;
        if projection.distance_m > TRAILHEAD_SNAP_M {
            return None;
        }
        SupportPoint::forge(projection.coord)
    }
}

enum CorpusTask {
    Acquiring(TrailData),
    Preparing(CorpusForge),
}

struct CorpusForge {
    event: Receiver<Result<CorpusArmament>>,
    _thread: thread::JoinHandle<()>,
}

struct ProjectionForge {
    next: usize,
    command: Sender<SavedTrail>,
    events: Receiver<(SavedTrail, SavedProjection)>,
    _thread: thread::JoinHandle<()>,
}

impl ProjectionForge {
    fn spawn(ctx: &egui::Context) -> Result<Self> {
        let (command, jobs) = bounded::<SavedTrail>(PROJECTION_EVENT_CAPACITY);
        let (publish, events) = bounded(PROJECTION_EVENT_CAPACITY);
        let wake = NativeWake::from_context(ctx);
        let thread = thread::Builder::new()
            .name("saved-trail-projector".to_owned())
            .spawn(move || {
                while let Ok(trail) = jobs.recv() {
                    let projection = SavedProjection::forge(&trail);
                    if publish.send((trail, projection)).is_err() {
                        break;
                    }
                    let _woken = wake.request_foreground_repaint();
                }
            })
            .context("spawn saved-trail projector")?;
        Ok(Self {
            next: 0,
            command,
            events,
            _thread: thread,
        })
    }

    /// Resume the library walk where backpressure stopped it. Reconciliation
    /// resets the cursor when entries move; admitted work is keyed by trail.
    fn fill(
        &mut self,
        trails: &[SavedTrail],
        projections: &mut BTreeMap<TrailId, Option<SavedProjection>>,
    ) {
        while let Some(trail) = trails.get(self.next) {
            if !projections.contains_key(&trail.id) {
                if self.command.is_full() || self.command.try_send(trail.clone()).is_err() {
                    break;
                }
                let prior = projections.insert(trail.id.clone(), None);
                debug_assert!(prior.is_none());
            }
            self.next += 1;
        }
    }
}

struct CorpusArmament {
    sinew: Sinew,
    parking: ParkingAtlas,
    source: Supply,
    regions: Vec<SurveyRegion>,
    region_names: BTreeMap<String, String>,
    legacy_routes: Vec<SavedTrail>,
}

impl CorpusForge {
    fn spawn(
        ctx: &egui::Context,
        root: PathBuf,
        read_legacy_routes: bool,
        offline: bool,
    ) -> Result<Self> {
        let (event_tx, event) = bounded(1);
        let worker_ctx = ctx.clone();
        let wake = NativeWake::from_context(ctx);
        let thread = thread::Builder::new()
            .name("trail-corpus-forge".to_owned())
            .spawn(move || {
                let _forge = tracing::info_span!(
                    target: "eternalist::startup",
                    "corpus.forge",
                    root = %root.display()
                )
                .entered();
                let result = (|| {
                    #[cfg(feature = "egui-test")]
                    if let Some(delay) = std::env::var("TRAILGEN_STALL_ARMAMENT_MS")
                        .ok()
                        .and_then(|raw| raw.parse::<u64>().ok())
                    {
                        thread::sleep(Duration::from_millis(delay));
                    }
                    let config =
                        product_phase!("corpus.data_config", trailgen_data::project_config(&root)?);
                    let (graph, parking_places) = product_phase!(
                        "corpus.load",
                        Project::load_corpus(&root, config.governed, offline)?
                    );
                    let legacy_routes = if read_legacy_routes {
                        product_phase!(
                            "corpus.legacy_routes",
                            Library::read_legacy_routes(&root, &graph)?
                        )
                    } else {
                        Vec::new()
                    };
                    let edge_index = Arc::new(product_phase!(
                        "corpus.edge_index",
                        EdgeIndex::forge(&graph)
                    ));
                    let parking = product_phase!(
                        "corpus.parking_atlas",
                        ParkingAtlas::forge(&parking_places, &graph, &edge_index)
                    );
                    let finder_index = Arc::new(product_phase!(
                        "corpus.finder_index",
                        WalkRealmIndex::finder(&graph)
                    ));
                    let atlas = product_phase!("corpus.atlas", Atlas::forge(&graph));
                    let forge = product_phase!(
                        "corpus.search_worker",
                        SearchForge::spawn(
                            &worker_ctx,
                            Arc::clone(&graph),
                            Arc::clone(&finder_index),
                        )?
                    );
                    let editor_forge = product_phase!(
                        "corpus.editor_worker",
                        EditorForge::spawn(
                            &worker_ctx,
                            Arc::clone(&graph),
                            Arc::clone(&edge_index)
                        )?
                    );
                    let bounds = config
                        .regions
                        .iter()
                        .map(|region| region.bounds)
                        .collect::<Vec<_>>();
                    let source = product_phase!(
                        "corpus.basemap_source",
                        map_source::project(&root, &graph, &bounds, offline)?
                    );
                    Ok(CorpusArmament {
                        sinew: Sinew {
                            graph,
                            edge_index,
                            finder_index,
                            forge,
                            editor_forge,
                            atlas,
                        },
                        parking,
                        source,
                        regions: config.regions,
                        region_names: config.region_names,
                        legacy_routes,
                    })
                })();
                let _sent = event_tx.send(result);
                let _woken = wake.request_foreground_repaint();
            })
            .context("spawn trail-corpus projection forge")?;
        Ok(Self {
            event,
            _thread: thread,
        })
    }
}

pub struct ReloadFrame {
    focus: Option<TrailId>,
    viewport: Camera,
    browse_viewport: Option<Camera>,
    latched_saved: Vec<TrailId>,
}

impl ReloadFrame {
    pub const fn browse(viewport: Camera) -> Self {
        Self {
            focus: None,
            viewport,
            browse_viewport: None,
            latched_saved: Vec::new(),
        }
    }

    pub const fn viewport(&self) -> Camera {
        self.viewport
    }
}

fn raise_region_vector(
    ctx: &egui::Context,
    root: &Path,
    regions: &[SurveyRegion],
    offline: bool,
) -> Result<Option<Basemap>> {
    region_vector_source(root, regions, offline)?
        .map(|source| Basemap::raise(ctx, source, TrailSheet, ENVELOPE))
        .transpose()
}

fn region_vector_source(
    root: &Path,
    regions: &[SurveyRegion],
    offline: bool,
) -> Result<Option<Supply>> {
    let bounds = regions
        .iter()
        .map(|region| region.bounds)
        .collect::<Vec<_>>();
    if bounds.is_empty() {
        return Ok(None);
    }
    map_source::for_regions(root, &bounds, offline).map(Some)
}

fn resurrect_workbench(
    session_state: &SessionState,
    regions_empty: bool,
) -> (Camera, WorkbenchView, Fit, String) {
    let browse_viewport = session_state.viewport;
    if let Some(draft) = session_state.manual_draft.clone() {
        let viewport = draft.viewport;
        let editor = TrailEditor::forge(
            draft.name,
            EditorOrigin::New,
            EditorReturn {
                focus: None,
                viewport: browse_viewport.unwrap_or(viewport),
            },
            draft.shape,
            draft.support_points,
        );
        return (
            viewport,
            WorkbenchView::Edit(Box::new(editor)),
            Fit::None,
            "Restored an unfinished trail; preparing its route…".to_owned(),
        );
    }
    let viewport = browse_viewport.unwrap_or(Camera::WORLD);
    let fit = match (browse_viewport, regions_empty) {
        (Some(_), _) => Fit::None,
        (None, false) => Fit::Regions,
        (None, true) => Fit::Graph,
    };
    (
        viewport,
        WorkbenchView::Browse,
        fit,
        "Preparing trail network…".to_owned(),
    )
}

fn initial_panel_activation(view: &WorkbenchView) -> Option<InspectorPanel> {
    (!matches!(view, WorkbenchView::Browse)).then_some(InspectorPanel::TrailDetails)
}

fn enter_raise_span(root: &Path) -> tracing::span::EnteredSpan {
    tracing::info_span!(
        target: "eternalist::startup",
        "trailgen.raise",
        root = %root.display()
    )
    .entered()
}

impl TrailApp {
    pub(crate) fn raise(
        ctx: &egui::Context,
        root: &Path,
        offline: bool,
        session_state_path: PathBuf,
        trail_data: trailgen_data::TrailDataConfig,
    ) -> Result<Self> {
        let mut app = Self::raise_shell(ctx, root, offline, session_state_path, trail_data)?;
        app.vector = product_phase!(
            "project.vector_field",
            raise_region_vector(ctx, &app.root, &app.regions, offline)
        )?;
        Ok(app.settled_after_raise())
    }

    pub(crate) fn raise_from_survey(
        ctx: &egui::Context,
        root: &Path,
        offline: bool,
        session_state_path: PathBuf,
        trail_data: trailgen_data::TrailDataConfig,
        retained_vector: &mut Basemap,
    ) -> Result<Self> {
        let app = Self::raise_shell(ctx, root, offline, session_state_path, trail_data)?;
        let source = region_vector_source(&app.root, &app.regions, offline)?
            .context("survey promotion has no map area")?;
        retained_vector.retarget(ctx, source)?;
        Ok(app.settled_after_raise())
    }

    pub(crate) fn inherit_survey_vector(&mut self, vector: Basemap) {
        assert!(
            self.vector.is_none(),
            "trail workbench already owns a basemap"
        );
        self.vector = Some(vector);
        self.parking_revision = self.parking_revision.saturating_add(1);
    }

    fn raise_shell(
        ctx: &egui::Context,
        root: &Path,
        offline: bool,
        session_state_path: PathBuf,
        trail_data: trailgen_data::TrailDataConfig,
    ) -> Result<Self> {
        let _open = enter_raise_span(root);
        let project = product_phase!("project.open", Project::open(root)?);
        let session_state = product_phase!(
            "project.session_state",
            SessionState::load(&session_state_path, &project.root)
        );
        let relief = product_phase!("project.relief", Relief::raise(ctx, &project.root)?);
        let civic = product_phase!(
            "project.civic_areas",
            CivicAreas::raise(ctx, &project.root, offline)?
        );
        let projection_forge = ProjectionForge::spawn(ctx)?;
        let export_forge = ExportForge::spawn(ctx)?;
        let legacy_routes_pending = project.library.legacy_routes_pending();
        let armament =
            CorpusForge::spawn(ctx, project.root.clone(), legacy_routes_pending, offline)?;
        let Project {
            root,
            config,
            library,
        } = project;
        let (viewport, view, fit, status) =
            resurrect_workbench(&session_state, trail_data.regions.is_empty());
        let panel_activation = initial_panel_activation(&view);
        let state_scribe = raise_state_scribe(ctx, &root, session_state_path)?;
        Ok(Self {
            root,
            name: config.name,
            sinew: None,
            editor_serial: 0,
            defaults: config.constraints,
            params: config.search,
            solver: config.solver,
            library,
            state_scribe,
            pending_state: None,
            dirty_state: DirtyState::default(),
            saved_projections: BTreeMap::new(),
            projection_forge,
            export_forge,
            last_exported: None,
            exporting: None,
            hovered_saved: None,
            latched_saved: Vec::new(),
            rename: None,
            candidates: None,
            results_open: false,
            edicts: EdgeEdicts::default(),
            edict_history: UndoLog::default(),
            search_due: None,
            view,
            panel_activation,
            delete_confirmation: None,
            sort: session_state.sort,
            trail_coloring: session_state.trail_coloring,
            viewport,
            map_probe: None,
            cartography: CartographicClock::new(viewport),
            scale_bar: ScaleBar::default(),
            focus_frame: FocusFrame::default(),
            fit,
            serial: 0,
            forge_phase: ForgePhase::Idle,
            trailhead_posture: TrailheadPosture::default(),
            trailhead_drag: None,
            vector: None,
            parking: ParkingAtlas::default(),
            parking_revision: 0,
            relief,
            regions: trail_data.regions,
            region_names: trail_data.region_names,
            civic,
            area_rename: None,
            corpus: Some(CorpusTask::Preparing(armament)),
            region_draft: RegionDraft::default(),
            area_handles: RegionHandles::default(),
            guide: CommandGuide::default(),
            panels: PanelNavigator::default(),
            boundary_draft: BoundaryDraft::default(),
            offline,
            panel_folds: session_state.panel_folds.clone(),
            inspector_scroll: session_state.inspector_scroll,
            observed_session_state: session_state,
            base_pace: BasePace::default(),
            pending_base_pace: None,
            water: forge_water(),
            living_wait: LivingWait::default(),
            status,
            trail_data_status: Some("Preparing trail network…".to_owned()),
            profile_cursor: ProfileCursor::default(),
            map_rect: egui::Rect::ZERO,
            map_regime: MapRegime::Browse,
            workspace_signal: None,
        })
    }

    fn settled_after_raise(mut self) -> Self {
        self.reconcile_saved_projections();
        self.observed_session_state = self.snapshot();
        self
    }

    pub fn pulse(
        &mut self,
        ui: &mut egui::Ui,
        configuration: &mut ConfigurationLedger<Configuration>,
        settings: &mut SettingsSheet,
        settings_attention: bool,
    ) -> Option<Action> {
        self.set_base_pace(configuration.live().base_pace());
        let mut drain = EVENT_DRAIN.arm();
        self.absorb_persistence();
        product_phase!(
            "pulse.corpus_events",
            self.absorb_corpus(ui.ctx(), &mut drain)
        );
        product_phase!(
            "pulse.editor_events",
            self.absorb_editor_events(ui.ctx(), &mut drain)
        );
        product_phase!(
            "pulse.exports",
            self.absorb_export_events(ui.ctx(), &mut drain)
        );
        product_phase!(
            "pulse.saved_projections",
            self.absorb_saved_projections(ui.ctx(), &mut drain)
        );
        if let Some(alarm) =
            product_phase!("pulse.civic_events", self.civic.pulse(ui.ctx(), &mut drain))
        {
            self.status = alarm;
        }
        product_phase!(
            "pulse.search_events",
            self.absorb_events(ui.ctx(), &mut drain)
        );
        product_phase!("pulse.input", {
            let guide_invoked = self.guide.take_shortcuts(ui.ctx());
            if !guide_invoked && !self.guide.is_open() {
                if let Some(dispatch) =
                    commands::canon().route(ui.ctx(), self.command_contexts(), |edict| {
                        self.edict_status(edict)
                    })
                {
                    self.apply_edict(dispatch);
                }
                self.take_keys(ui.ctx());
            }
        });
        let profile_owner = self.profile_owner();
        self.profile_cursor.bind(profile_owner);
        self.hovered_saved = None;
        self.profile_cursor.marker = None;
        let mut panels = std::mem::take(&mut self.panels);
        let inspector = product_phase!(
            "pulse.inspector",
            Inspector::new("trail-inspector")
                .scroll_id("trail-inspector-scroll")
                .scroll_offset(self.inspector_scroll)
                .show(ui, |ui| {
                    self.inspector(ui, &mut panels, settings, settings_attention);
                })
        );
        self.panels = panels;
        self.inspector_scroll = inspector.scroll_offset;
        if let Some(pace) = self.pending_base_pace.take()
            && configuration
                .revise(|configuration| configuration.set_base_pace(pace))
                .is_ok()
        {
            self.set_base_pace(configuration.live().base_pace());
        }
        // Moving-wall impulses starve presentation during concurrent search;
        // scroll displacement retains water response within the 40 ms cadence law.
        self.water.heave(ui.ctx(), inspector.scroll_offset);
        let _center = product_phase!(
            "pulse.arena",
            egui::CentralPanel::default()
                .frame(egui::Frame::new())
                .show(ui, |ui| self.arena(ui))
        );
        product_phase!("pulse.command_guide", self.command_guide(ui));
        self.observe_persistence();
        self.workspace_signal.take()
    }

    pub fn service_deadline(&self, _now: Instant) -> Option<Instant> {
        let search = (!self.forge_phase.active())
            .then_some(self.search_due)
            .flatten();
        self.state_scribe
            .deadline()
            .into_iter()
            .chain(self.civic.service_deadline())
            .chain(self.vector.as_ref().and_then(Basemap::service_deadline))
            .chain(search)
            .min()
    }

    pub fn service_deadline_reached(&mut self, now: Instant) -> bool {
        let mut changed = if self.search_due.is_some_and(|deadline| deadline <= now)
            && !self.forge_phase.active()
        {
            self.strike();
            true
        } else {
            false
        };
        if let Some(vector) = &mut self.vector {
            changed |= vector.service_deadline_reached(now);
        }
        changed |= self.civic.service_deadline_reached(now);
        if self
            .state_scribe
            .deadline()
            .is_some_and(|deadline| deadline <= now)
        {
            let state = self.durable_state();
            let pending = state.clone();
            match self.state_scribe.tend(now, || state) {
                Ok(Some(sequence)) => self.accept_submission(sequence, pending),
                Ok(None) => {}
                Err(error) => {
                    self.status = format!("Could not submit persistent state: {error:#}");
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn set_base_pace(&mut self, base_pace: BasePace) {
        if self.base_pace != base_pace {
            self.base_pace = base_pace;
            self.schedule_revision();
        }
    }

    pub const fn water_mut(&mut self) -> &mut Surface {
        &mut self.water
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn window_title(&self) -> String {
        let trail = match &self.view {
            WorkbenchView::Focus(Focus::Candidate { identity }) => self
                .candidates
                .as_ref()
                .and_then(|run| run.slot(*identity).and_then(|slot| run.routes.get(slot)))
                .map(|route| route.name.as_str()),
            WorkbenchView::Focus(Focus::Saved(id)) => {
                self.library.trail(id).map(|trail| trail.name.as_str())
            }
            WorkbenchView::Edit(editor) => Some(editor.name.as_str()),
            WorkbenchView::Browse => None,
        };
        trail.map_or_else(
            || format!("{} · trailgen", self.name),
            |trail| format!("{trail} · {} · trailgen", self.name),
        )
    }

    pub fn reload_frame(&self) -> ReloadFrame {
        match self.view.focus() {
            Some(Focus::Saved(id)) => ReloadFrame {
                focus: Some(id.clone()),
                viewport: self.viewport,
                browse_viewport: self.focus_frame.return_to,
                latched_saved: self.latched_saved.clone(),
            },
            Some(Focus::Candidate { .. }) | None => ReloadFrame {
                focus: None,
                viewport: self.viewport,
                browse_viewport: None,
                latched_saved: self.latched_saved.clone(),
            },
        }
    }

    pub fn restore_reload_frame(&mut self, frame: ReloadFrame) {
        self.viewport = frame.viewport;
        self.fit = Fit::None;
        self.latched_saved = frame.latched_saved;
        self.reconcile_latched_saved();
        self.delete_confirmation = None;
        if let Some(id) = frame.focus.filter(|id| self.library.trail(id).is_some()) {
            self.view = WorkbenchView::Focus(Focus::Saved(id));
            self.panel_activation = Some(InspectorPanel::TrailDetails);
            self.focus_frame.return_to = frame.browse_viewport;
        } else {
            self.view = WorkbenchView::Browse;
            self.panel_activation = None;
            self.focus_frame = FocusFrame::default();
        }
    }

    #[cfg(feature = "egui-test")]
    pub(crate) fn witness_state(&self, text_edit_focused: bool) -> crate::witness::State {
        let view = match &self.view {
            WorkbenchView::Browse => trailgen_contract::View::Browse,
            WorkbenchView::Focus(Focus::Candidate { .. }) => {
                trailgen_contract::View::FocusCandidate
            }
            WorkbenchView::Focus(Focus::Saved(_)) => trailgen_contract::View::FocusSaved,
            WorkbenchView::Edit(_) => trailgen_contract::View::Edit,
        };
        crate::witness::State {
            contract: trailgen_contract::UI_FINGERPRINT,
            workspace: if self.sinew.is_some() {
                trailgen_contract::Workspace::Trail
            } else {
                trailgen_contract::Workspace::Preparing
            },
            view,
            rename_active: self.rename.is_some()
                || self.area_rename.is_some()
                || self
                    .view
                    .editor()
                    .is_some_and(|editor| editor.name_draft.is_some()),
            guide_open: self.guide.is_open(),
            text_edit_focused,
            saved_trails: self.library.trails().len(),
            visible_saved: self
                .latched_saved
                .iter()
                .filter(|id| {
                    self.saved_projections
                        .get(*id)
                        .and_then(Option::as_ref)
                        .is_some()
                })
                .count(),
            last_exported: self
                .last_exported
                .as_ref()
                .map(|identity| identity.as_str().to_owned()),
            candidates: self
                .candidates
                .as_ref()
                .map_or(0, |portfolio| portfolio.routes.len()),
            base_pace_kmh: Some(self.base_pace.kmh()),
            settings: crate::witness::Settings::default(),
            map: self.map_rect.is_positive().then(|| {
                crate::witness::MapState::forge(
                    self.map_rect,
                    self.viewport.center.xy(),
                    self.viewport.zoom.world_points(),
                    self.trail_coloring,
                    self.vector
                        .as_ref()
                        .map_or(0, Basemap::presented_tile_count),
                    self.vector.as_ref().is_some_and(Basemap::painted) && self.relief.settled(),
                    self.vector.as_ref().is_some_and(Basemap::archived),
                    self.vector.as_ref().map_or(0, Basemap::marker_count),
                    self.map_probe.map(|coord| [coord.lon, coord.lat]),
                )
            }),
            areas: Some(crate::witness::AreaState {
                regions: self.regions.len(),
                drawing: self.region_draft.active(),
                resizing: self
                    .area_handles
                    .resizing()
                    .map(|(slot, corner)| crate::witness::AreaResizeState { slot, corner }),
            }),
            civic: Some(crate::witness::CivicState {
                active: self.civic.rows().len(),
                ready: self
                    .civic
                    .rows()
                    .iter()
                    .filter(|row| matches!(row.state, CivicRowState::Ready(_)))
                    .count(),
                preparing: self
                    .civic
                    .rows()
                    .iter()
                    .filter(|row| matches!(row.state, CivicRowState::Preparing))
                    .count(),
                suggestions: self.civic.suggestions().len(),
            }),
            editor: self.witness_editor(),
            search: Some(self.witness_search()),
            survey: None,
            profile: Some(self.witness_profile()),
        }
    }

    #[cfg(feature = "egui-test")]
    fn witness_editor(&self) -> Option<crate::witness::EditorState> {
        self.view
            .editor()
            .map(|editor| crate::witness::EditorState {
                origin: match &editor.origin {
                    EditorOrigin::New => trailgen_contract::EditorOrigin::New,
                    EditorOrigin::Candidate => trailgen_contract::EditorOrigin::Candidate,
                    EditorOrigin::Saved(_) => trailgen_contract::EditorOrigin::Saved,
                },
                shape: contract_route_shape(editor.shape),
                ready: editor.ready(),
                dragging_support: editor.drag.as_ref().map(|drag| drag.slot),
                support_points: editor
                    .support_points
                    .iter()
                    .map(|support| {
                        let coord = support.coord();
                        [coord.lon, coord.lat]
                    })
                    .collect(),
                coordinate_callouts: editor
                    .coordinate_callouts
                    .iter()
                    .enumerate()
                    .filter_map(|(slot, visible)| visible.then_some(slot))
                    .collect(),
                fault_support: editor.fault.as_ref().and_then(|fault| fault.support_slot),
                route_signature: editor
                    .realization
                    .as_ref()
                    .map(TrailRealization::walk_fingerprint),
                redo_depth: if editor.can_redo() {
                    editor.history.redo_depth()
                } else {
                    0
                },
            })
    }

    #[cfg(feature = "egui-test")]
    fn witness_search(&self) -> crate::witness::SearchState {
        let recipe = self.library.search();
        crate::witness::SearchState {
            phase: if self.forge_phase.active() {
                trailgen_contract::SearchPhase::Running
            } else {
                trailgen_contract::SearchPhase::Idle
            },
            corpus: if self.corpus.is_some() {
                trailgen_contract::CorpusPhase::Updating
            } else {
                trailgen_contract::CorpusPhase::Idle
            },
            results: if self.results_open {
                trailgen_contract::ResultsPhase::Open
            } else {
                trailgen_contract::ResultsPhase::Dormant
            },
            trailhead: recipe.trailhead.is_some(),
            boundary: match (recipe.boundary.is_some(), self.boundary_draft.active()) {
                (false, false) => BoundaryPhase::Unlimited,
                (false, true) => BoundaryPhase::Drawing,
                (true, false) => BoundaryPhase::Committed,
                (true, true) => BoundaryPhase::Redrawing,
            },
            required: self.edicts.required_count(),
            forbidden: self.edicts.forbidden_count(),
            revision_scheduled: self.search_due.is_some(),
        }
    }

    #[cfg(feature = "egui-test")]
    fn witness_profile(&self) -> crate::witness::ProfileState {
        crate::witness::ProfileState {
            visible: self
                .view
                .editor()
                .is_some_and(|editor| editor.profile.is_some())
                || (self.view.focus().is_some() && self.has_profile()),
            locked: self.profile_cursor.locked_m.is_some(),
            marker: self.profile_cursor.marker.is_some(),
        }
    }

    pub fn water_frame(
        &mut self,
        ctx: &egui::Context,
        pixels_per_point: f32,
        tooltip_rects: &[egui::Rect],
    ) -> WaterFrame {
        self.living_wait.compose(ctx, &mut self.water);
        self.water.frame(ctx, pixels_per_point, tooltip_rects, None)
    }

    const fn command_contexts(&self) -> &'static [CommandContext] {
        match &self.view {
            WorkbenchView::Browse => &[CommandContext::Finder, CommandContext::TrailDetails],
            WorkbenchView::Focus(_) => &[
                CommandContext::Focus,
                CommandContext::Finder,
                CommandContext::TrailDetails,
            ],
            WorkbenchView::Edit(_) => &[CommandContext::Editor],
        }
    }

    const fn command_guide_groups(&self) -> &'static [GuideGroup] {
        match &self.view {
            WorkbenchView::Browse => &commands::FINDER_GUIDE_GROUPS,
            WorkbenchView::Focus(Focus::Candidate { .. }) => &commands::CANDIDATE_GUIDE_GROUPS,
            WorkbenchView::Focus(Focus::Saved(_)) => &commands::SAVED_GUIDE_GROUPS,
            WorkbenchView::Edit(_) => &commands::EDITOR_GUIDE_GROUPS,
        }
    }

    fn edict_status(&self, edict: Edict) -> CommandStatus<'static> {
        match edict {
            Edict::OpenProjects if self.view.is_editing() => {
                CommandStatus::Disabled("save or discard the trail edit first")
            }
            Edict::FindTrails if self.forge_phase.active() => CommandStatus::Hidden,
            Edict::FindTrails | Edict::NewTrail if self.sinew.is_none() => {
                CommandStatus::Disabled("the trail network is still preparing")
            }
            Edict::FindTrails if self.corpus.is_some() => {
                CommandStatus::Disabled("the trail network is being updated")
            }
            Edict::FindTrails if self.search_validation().is_some() => {
                CommandStatus::Disabled("complete a valid trail recipe first")
            }
            Edict::StopSearch
                if matches!(
                    self.forge_phase,
                    ForgePhase::Striking { stopping: true, .. }
                ) =>
            {
                CommandStatus::Disabled("the search is already stopping")
            }
            Edict::StopSearch if self.forge_phase.active() => CommandStatus::Enabled,
            Edict::NewTrail
                if self.view.is_editing()
                    || matches!(self.view.focus(), Some(Focus::Candidate { .. })) =>
            {
                CommandStatus::Disabled("discard or save the existing trail first")
            }
            Edict::NewTrail if self.forge_phase.active() || self.corpus.is_some() => {
                CommandStatus::Disabled("wait for the current operation to finish")
            }
            Edict::UndoSearchEdit if self.edict_history.can_undo() => CommandStatus::Enabled,
            Edict::UndoSearchEdit => CommandStatus::Disabled("there is no segment edit to undo"),
            Edict::RedoSearchEdit if self.edict_history.can_redo() => CommandStatus::Enabled,
            Edict::RedoSearchEdit => CommandStatus::Disabled("there is no segment edit to redo"),
            Edict::EditTrail if self.sinew.is_none() || self.corpus.is_some() => {
                CommandStatus::Disabled("wait for the trail network to finish updating")
            }
            Edict::EditTrail if self.focus_design().is_none() => {
                CommandStatus::Disabled("this legacy trail has no support-point design")
            }
            Edict::SaveCandidate if matches!(self.view.focus(), Some(Focus::Saved(_))) => {
                CommandStatus::Hidden
            }
            Edict::SaveCandidate if self.sinew.is_none() || self.corpus.is_some() => {
                CommandStatus::Disabled("wait for the trail network to finish updating")
            }
            Edict::RenameFocused if matches!(self.view.focus(), Some(Focus::Candidate { .. })) => {
                CommandStatus::Hidden
            }
            Edict::UndoTrailEdit if self.view.editor().is_some_and(TrailEditor::can_undo) => {
                CommandStatus::Enabled
            }
            Edict::UndoTrailEdit => CommandStatus::Disabled("there is no trail edit to undo"),
            Edict::RedoTrailEdit if self.view.editor().is_some_and(TrailEditor::can_redo) => {
                CommandStatus::Enabled
            }
            Edict::RedoTrailEdit => CommandStatus::Disabled("there is no trail edit to redo"),
            Edict::SaveTrail if self.view.editor().is_some_and(TrailEditor::ready) => {
                CommandStatus::Enabled
            }
            Edict::SaveTrail => CommandStatus::Disabled("the trail design is not ready to save"),
            Edict::CreateProject
            | Edict::OpenProject
            | Edict::DrawMapArea
            | Edict::RefreshMapAreas
            | Edict::StopSearch => CommandStatus::Hidden,
            Edict::OpenProjects
            | Edict::FindTrails
            | Edict::NewTrail
            | Edict::EditTrail
            | Edict::SaveCandidate
            | Edict::RenameFocused
            | Edict::DiscardTrailEdit
            | Edict::RenameEditor => CommandStatus::Enabled,
        }
    }

    fn apply_edict(&mut self, dispatch: CommandDispatch<'_, Edict>) {
        let edict = match dispatch {
            CommandDispatch::Invoke(edict) => edict,
            CommandDispatch::Refused { reason, .. } => {
                self.status = format!("Unavailable: {reason}.");
                return;
            }
        };
        match edict {
            Edict::OpenProjects => self.workspace_signal = Some(Action::Projects),
            Edict::FindTrails => {
                if let Some(fault) = self.search_validation() {
                    self.status = format!("Could not find trails: {fault}");
                } else {
                    self.strike();
                }
            }
            Edict::StopSearch => self.stop_search(),
            Edict::NewTrail => self.begin_editor(EditorOrigin::New, None),
            Edict::UndoSearchEdit => self.undo_edict(),
            Edict::RedoSearchEdit => self.redo_edict(),
            Edict::EditTrail => self.edit_focus(),
            Edict::SaveCandidate => self.save_focused_candidate(),
            Edict::RenameFocused => {
                if let Some(Focus::Saved(id)) = self.view.focus().cloned() {
                    self.begin_rename(id);
                }
            }
            Edict::DiscardTrailEdit => self.discard_editor(),
            Edict::UndoTrailEdit => self.undo_editor(),
            Edict::RedoTrailEdit => self.redo_editor(),
            Edict::SaveTrail => self.save_editor(),
            Edict::RenameEditor => self.begin_editor_rename(),
            Edict::CreateProject
            | Edict::OpenProject
            | Edict::DrawMapArea
            | Edict::RefreshMapAreas => {
                "That command belongs to another Trailgen workspace.".clone_into(&mut self.status);
            }
        }
    }

    fn search_validation(&self) -> Option<String> {
        self.sinew
            .as_ref()
            .context("trail network is still preparing")
            .and_then(|sinew| {
                self.search_request(self.serial.saturating_add(1))
                    .and_then(|request| request.validate(&sinew.graph))
            })
            .err()
            .map(|error| error.to_string())
    }

    fn command_guide(&mut self, ui: &egui::Ui) {
        let contexts = self.command_contexts();
        let guide_groups = self.command_guide_groups();
        let mut guide = std::mem::take(&mut self.guide);
        guide.show(
            ui.ctx(),
            commands::canon(),
            contexts,
            commands::scope_name,
            |edict| self.edict_status(edict),
            guide_groups,
        );
        self.guide = guide;
    }

    fn arena(&mut self, ui: &mut egui::Ui) {
        if let Some(editor) = self.view.editor() {
            if editor.profile.is_some() {
                let _profile = egui::Panel::bottom("trail-profile")
                    .exact_size(PROFILE_HEIGHT)
                    .show(ui, |ui| self.profile(ui));
            }
        } else if self.view.focus().is_some() {
            if self.has_profile() {
                let _profile = egui::Panel::bottom("trail-profile")
                    .exact_size(PROFILE_HEIGHT)
                    .show(ui, |ui| self.profile(ui));
            }
        } else if self.results_open {
            let _results = egui::Panel::bottom("trail-results")
                .exact_size(RESULTS_HEIGHT)
                .show(ui, |ui| self.results_gallery(ui));
        }
        let _map = egui::CentralPanel::default().show(ui, |ui| self.map(ui));
    }

    fn results_gallery(&mut self, ui: &mut egui::Ui) {
        let Some(run) = self.candidates.as_ref() else {
            let striking = matches!(self.forge_phase, ForgePhase::Striking { .. });
            gallery_empty(
                ui,
                if striking {
                    "FINDING TRAILS…"
                } else {
                    "NO RESULTS YET"
                },
            );
            return;
        };
        if run.routes.is_empty() {
            gallery_empty(ui, "NO TRAILS MATCHED THIS SEARCH");
            return;
        }
        let order = gallery::order_candidates(&run.routes, self.sort);
        let mut opened = None;
        let scroll = egui::ScrollArea::horizontal()
            .id_salt("trail-results-rack")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                let _rack = ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    for slot in order.iter().copied() {
                        let identity = run.identities[slot];
                        let active = self
                            .view
                            .focus()
                            .is_some_and(|focus| *focus == Focus::Candidate { identity });
                        let response = gallery::candidate_tile(
                            ui,
                            &run.routes[slot],
                            &run.previews[slot],
                            self.base_pace,
                            identity,
                            active,
                        );
                        #[cfg(feature = "egui-test")]
                        if let Some(member) = TargetClass::Candidate.member(&identity.to_string()) {
                            crate::witness::anchor(ui, member, response.rect);
                        }
                        if response.hovered() {
                            self.water.hover(("candidate", slot), response.rect);
                        }
                        if response.clicked() {
                            opened = Some((identity, response.rect));
                        }
                    }
                    ui.add_space(6.0);
                });
            });
        self.water.heave(ui.ctx(), scroll.state.offset.x);
        if let Some((identity, rect)) = opened {
            let changed = !matches!(
                self.view.focus(),
                Some(Focus::Candidate { identity: active }) if *active == identity
            );
            if changed {
                self.enter_focus(Focus::Candidate { identity });
                self.water.click(rect);
                ui.ctx()
                    .request_discard("candidate changed the workbench structure");
            }
        }
    }

    fn profile(&mut self, ui: &mut egui::Ui) {
        ui.add_space(5.0);
        let _label = ui.label(chrome::eyebrow("ELEVATION · TERRAIN"));
        let profile_owner = self.profile_owner();
        self.profile_cursor.bind(profile_owner);
        let profile = if let Some(editor) = self.view.editor() {
            editor.profile.as_ref()
        } else {
            match self.view.focus() {
                Some(Focus::Candidate { identity }) => self
                    .candidates
                    .as_ref()
                    .and_then(|run| run.slot(*identity).and_then(|slot| run.profiles.get(slot)))
                    .and_then(Option::as_deref),
                Some(Focus::Saved(id)) => self
                    .saved_projections
                    .get(id)
                    .and_then(Option::as_ref)
                    .and_then(|projection| projection.profile.as_ref()),
                None => None,
            }
        };
        if let Some(profile) = profile {
            let probe = profile.show(
                ui,
                ui.available_height() - 3.0,
                self.profile_cursor.locked_m,
            );
            crate::witness::anchor(ui, Target::Profile, probe.response.rect);
            chrome::shallow_tension(ui, &probe.response);
            let active_m = self.profile_cursor.resolve(
                probe.hovered_m,
                probe.response.clicked(),
                probe.response.secondary_clicked(),
            );
            self.profile_cursor.marker = active_m.and_then(|distance| profile.coord_at(distance));
            if probe.response.hovered() {
                self.water.hover("trail-profile", probe.response.rect);
            }
            let _response = probe
                .response
                .on_hover_text("Left-click to lock this point · right-click to release");
        } else {
            self.profile_cursor.bind(None);
        }
    }

    fn profile_owner(&self) -> Option<ProfileOwner> {
        match self.view.editor() {
            Some(_) => Some(ProfileOwner::Editor),
            None => match self.view.focus() {
                Some(Focus::Candidate { identity }) => Some(ProfileOwner::Candidate(*identity)),
                Some(Focus::Saved(id)) => Some(ProfileOwner::Saved(id.clone())),
                None => None,
            },
        }
    }

    fn schedule_revision(&mut self) {
        if self.candidates.is_none() {
            return;
        }
        if matches!(self.view, WorkbenchView::Focus(Focus::Candidate { .. })) {
            self.leave_focus();
        }
        self.search_due = Some(Instant::now() + SEARCH_SETTLE);
        if self.forge_phase.active() {
            self.stop_search();
        }
    }

    fn edict_segment(&mut self, requested: Coord, forbidden: bool) {
        let Some(sinew) = &self.sinew else {
            return;
        };
        let Some(projection) = sinew.finder_index.edges().project(&sinew.graph, requested) else {
            return;
        };
        if projection.distance_m
            > Frame::new(self.viewport, self.map_rect).meters_per_point() * 11.0
        {
            "Click closer to a trail segment.".clone_into(&mut self.status);
            return;
        }
        let before = self.edicts.clone();
        if forbidden {
            self.edicts.toggle_forbidden(projection.edge);
        } else {
            self.edicts.toggle_required(projection.edge);
        }
        self.edict_history.commit(before);
        let disposition = self.edicts.disposition(projection.edge);
        self.dissolve_focus();
        match disposition {
            EdgeDisposition::Required => "Segment required. Revising trails…",
            EdgeDisposition::Forbidden => "Segment excluded. Revising trails…",
            EdgeDisposition::Free => "Segment rule removed. Revising trails…",
        }
        .clone_into(&mut self.status);
        self.schedule_revision();
    }

    fn undo_edict(&mut self) {
        let Some(edicts) = self.edict_history.undo(self.edicts.clone()) else {
            return;
        };
        self.edicts = edicts;
        "Segment rule undone. Revising trails…".clone_into(&mut self.status);
        self.schedule_revision();
    }

    fn redo_edict(&mut self) {
        let Some(edicts) = self.edict_history.redo(self.edicts.clone()) else {
            return;
        };
        self.edicts = edicts;
        "Segment rule restored. Revising trails…".clone_into(&mut self.status);
        self.schedule_revision();
    }

    fn strike(&mut self) {
        self.trailhead_posture = TrailheadPosture::Revealed;
        self.search_due = None;
        self.serial = self.serial.saturating_add(1);
        self.editor_serial = self.editor_serial.saturating_add(1);
        let launch = self.search_request(self.serial).and_then(|request| {
            let sinew = self
                .sinew
                .as_ref()
                .context("trail network is still preparing")?;
            let progress = if request.boundary.is_some() {
                SearchProgress {
                    stage: SearchStage::Preparing,
                    explored: 0,
                    limit: sinew.graph.edges.len(),
                    candidates: 0,
                }
            } else {
                SearchProgress {
                    stage: SearchStage::Exploring,
                    explored: 0,
                    limit: request.params.max_frontier,
                    candidates: 0,
                }
            };
            sinew.forge.strike(request).map(|handle| (handle, progress))
        });
        match launch {
            Ok((handle, progress)) => {
                self.results_open = true;
                self.forge_phase = ForgePhase::Striking {
                    serial: self.serial,
                    handle,
                    progress,
                    stopping: false,
                };
                self.status = search_progress_text(progress);
            }
            Err(err) => self.status = format!("Could not start this search: {err:#}"),
        }
    }

    fn stop_search(&mut self) {
        let ForgePhase::Striking {
            handle, stopping, ..
        } = &mut self.forge_phase
        else {
            return;
        };
        handle.stop();
        *stopping = true;
        "Stopping trail search…".clone_into(&mut self.status);
    }

    fn search_request(&self, serial: u64) -> Result<SearchRequest> {
        let sinew = self
            .sinew
            .as_ref()
            .context("trail network is still preparing")?;
        let recipe = self.library.search();
        let start = recipe.bind_trailhead(
            TrailheadTarget::Recorded,
            &sinew.graph,
            &sinew.finder_index,
            &self.defaults,
            TRAILHEAD_SNAP_M,
        )?;
        let mut params = self.params;
        params.keep = params.keep.max(CANDIDATE_COUNT);
        let warmth = self
            .candidates
            .as_ref()
            .map_or_else(CandidateWarmth::default, CandidatePortfolio::warmth);
        if !warmth.routes().is_empty() {
            params.seed = params
                .seed
                .wrapping_add(serial.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        }
        let mut constraints = recipe.constraints(&self.defaults)?;
        let pace = self.base_pace;
        constraints.min_moving_time_s = pace.population_time_s(constraints.min_moving_time_s);
        constraints.max_moving_time_s = pace.population_time_s(constraints.max_moving_time_s);
        Ok(SearchRequest {
            serial,
            start,
            boundary: recipe.boundary.clone(),
            constraints,
            params,
            solver: self.solver,
            count: CANDIDATE_COUNT,
            manual_defaults: self.defaults.clone(),
            edicts: self.edicts.clone(),
            warmth,
        })
    }

    fn absorb_events(&mut self, ctx: &egui::Context, drain: &mut Drain) {
        let events = self.take_search_events(ctx, drain);
        for event in events {
            let active = self.forge_phase.serial();
            // Stop fences publication immediately. A Found already queued by
            // the worker still settles its serial, but cannot resurrect Clear
            // or replace the portfolio the user stopped on.
            let publish = match self.forge_phase {
                ForgePhase::Striking { stopping: true, .. } => None,
                _ => active,
            };
            match event {
                SearchEvent::Progress { serial, progress } if publish == Some(serial) => {
                    if let ForgePhase::Striking {
                        progress: current, ..
                    } = &mut self.forge_phase
                    {
                        *current = progress;
                        self.status = search_progress_text(progress);
                    }
                }
                SearchEvent::Preview {
                    serial,
                    portfolio,
                    elapsed,
                } if publish == Some(serial) => {
                    let count = portfolio.routes.len();
                    self.results_open = true;
                    self.candidates = Some(*portfolio);
                    self.reconcile_candidate_focus();
                    self.status = format!(
                        "Found {count} trail(s) in {}. Still searching…",
                        duration(elapsed)
                    );
                    ctx.request_repaint();
                }
                SearchEvent::Found {
                    serial,
                    portfolio,
                    elapsed,
                } if publish == Some(serial) => {
                    self.forge_phase = ForgePhase::Idle;
                    let count = portfolio.routes.len();
                    self.results_open = true;
                    self.candidates = Some(*portfolio);
                    self.reconcile_candidate_focus();
                    self.status = if count == 0 {
                        format!("No trails matched in {}.", duration(elapsed))
                    } else {
                        format!("Found {count} trail(s) in {}.", duration(elapsed))
                    };
                    ctx.request_repaint();
                }
                SearchEvent::PreparingResults {
                    serial,
                    count,
                    elapsed,
                } if publish == Some(serial) => {
                    if let ForgePhase::Striking { progress, .. } = &mut self.forge_phase {
                        *progress = SearchProgress {
                            stage: SearchStage::Ranking,
                            explored: count,
                            limit: count,
                            candidates: count,
                        };
                        self.status = format!(
                            "Found {count} trail(s) in {}. Preparing display…",
                            duration(elapsed)
                        );
                    }
                    ctx.request_repaint();
                }
                SearchEvent::Stopped { serial, elapsed }
                | SearchEvent::Found {
                    serial, elapsed, ..
                } if active == Some(serial) => {
                    self.forge_phase = ForgePhase::Idle;
                    self.status = format!(
                        "Search stopped after {}. Previous results are unchanged.",
                        duration(elapsed)
                    );
                    ctx.request_repaint();
                }
                SearchEvent::Progress { .. }
                | SearchEvent::Preview { .. }
                | SearchEvent::PreparingResults { .. }
                | SearchEvent::Found { .. }
                | SearchEvent::Stopped { .. } => {}
            }
        }
        self.relief.absorb();
    }

    fn take_search_events(&self, ctx: &egui::Context, drain: &mut Drain) -> Vec<SearchEvent> {
        let Some(sinew) = &self.sinew else {
            return Vec::new();
        };
        let mut events = Vec::new();
        while let Some(event) = drain.receive(&sinew.forge.events) {
            events.push(event);
        }
        if !sinew.forge.events.is_empty() {
            ctx.request_repaint();
        }
        events
    }

    fn reconcile_candidate_focus(&mut self) {
        let alive = |identity| {
            self.candidates
                .as_ref()
                .is_some_and(|run| run.slot(identity).is_some())
        };
        let focused_missing = matches!(
            self.view.focus(),
            Some(Focus::Candidate { identity }) if !alive(*identity)
        );
        if focused_missing {
            self.leave_focus();
            return;
        }
        let returning_missing = self
            .view
            .editor()
            .and_then(|editor| editor.return_to.focus.as_ref())
            .is_some_and(
                |focus| matches!(focus, Focus::Candidate { identity } if !alive(*identity)),
            );
        if returning_missing {
            let viewport = self.focus_frame.pop();
            if let Some(editor) = self.view.editor_mut() {
                editor.return_to.focus = None;
                if let Some(viewport) = viewport {
                    editor.return_to.viewport = viewport;
                }
            }
        }
    }

    fn strike_corpus(&mut self, ctx: &egui::Context, mutation: TrailDataMutation) -> Result<()> {
        anyhow::ensure!(self.corpus.is_none(), "trail update already running");
        self.corpus = Some(CorpusTask::Acquiring(TrailData::spawn(
            ctx,
            self.root.clone(),
            mutation,
        )?));
        self.trail_data_status = Some("Updating trails…".to_owned());
        Ok(())
    }

    fn absorb_corpus(&mut self, ctx: &egui::Context, drain: &mut Drain) {
        let Some(task) = &self.corpus else {
            return;
        };
        if let CorpusTask::Preparing(forge) = task {
            let Some(result) = drain.receive(&forge.event) else {
                return;
            };
            self.corpus = None;
            let initial = self.sinew.is_none();
            match result.and_then(|armament| self.install_armament(ctx, armament)) {
                Ok(()) => {}
                Err(err) => {
                    if initial {
                        self.status = format!("Could not prepare trail network: {err:#}");
                        self.trail_data_status = Some("Trail preparation failed.".to_owned());
                    } else {
                        self.status = format!("Could not install updated trail data: {err:#}");
                        self.trail_data_status = Some("Trail update failed.".to_owned());
                    }
                }
            }
            return;
        }
        let CorpusTask::Acquiring(corpus) = task else {
            unreachable!("corpus task was exhaustively matched");
        };
        let Some(event) = corpus.poll(ctx, drain) else {
            return;
        };
        match event {
            TrailDataEvent::Progress(status) => self.trail_data_status = Some(status),
            TrailDataEvent::Ready(Some(summary)) => {
                self.regions = summary.regions;
                self.trail_data_status = Some("Preparing the updated trail map…".to_owned());
                match CorpusForge::spawn(ctx, self.root.clone(), false, self.offline) {
                    Ok(forge) => self.corpus = Some(CorpusTask::Preparing(forge)),
                    Err(err) => {
                        self.corpus = None;
                        self.status = format!("Could not prepare updated trail data: {err:#}");
                        self.trail_data_status = Some("Trail update failed.".to_owned());
                    }
                }
            }
            TrailDataEvent::Ready(None) => {
                self.regions.clear();
                self.region_names.clear();
                self.trail_data_status = Some("No map areas downloaded.".to_owned());
                self.workspace_signal = Some(Action::Reload);
                self.corpus = None;
                self.inscribe_library();
            }
            TrailDataEvent::Fault(fault) => {
                self.status = format!("Trail update failed: {fault}");
                self.trail_data_status = Some("Trail update failed.".to_owned());
                if let Ok(config) = trailgen_data::project_config(&self.root) {
                    self.regions = config.regions;
                    self.region_names = config.region_names;
                }
                self.corpus = None;
            }
        }
    }

    fn install_armament(&mut self, ctx: &egui::Context, armament: CorpusArmament) -> Result<()> {
        let initial = self.sinew.is_none();
        let restoring_manual = initial
            && self
                .view
                .editor()
                .is_some_and(|editor| matches!(editor.origin, EditorOrigin::New));
        anyhow::ensure!(
            !self.view.is_editing() || restoring_manual,
            "finish the active trail edit before installing new trail data"
        );
        if !initial {
            self.relief.retarget(ctx, &self.root)?;
        }
        if let Some(basemap) = &mut self.vector {
            if !initial {
                basemap.retarget(ctx, armament.source)?;
            }
        } else {
            self.vector = Some(Basemap::raise(ctx, armament.source, TrailSheet, ENVELOPE)?);
        }
        self.parking_revision = self.parking_revision.saturating_add(1);
        let parking_retired = std::mem::replace(&mut self.parking, armament.parking);
        ctx.request_repaint();
        if !initial {
            if matches!(self.view.focus(), Some(Focus::Candidate { .. })) {
                self.dissolve_focus();
            }
            self.serial = self.serial.saturating_add(1);
            self.search_due = None;
            self.results_open = false;
            self.edicts.clear();
            self.edict_history.clear();
        }
        let retired = (
            self.sinew.replace(armament.sinew),
            std::mem::take(&mut self.candidates),
            std::mem::take(&mut self.forge_phase),
            parking_retired,
        );
        let _reaper = thread::Builder::new()
            .name("trail-corpus-reaper".to_owned())
            .spawn(move || drop(retired));
        if !initial {
            self.regions = armament.regions;
            self.region_names = armament.region_names;
        }
        if self.library.legacy_routes_pending()
            && self.library.absorb_legacy_routes(armament.legacy_routes)
        {
            self.reconcile_saved_projections();
        }
        self.profile_cursor.bind(self.profile_owner());
        self.trail_data_status = Some(format!(
            "Trail data ready in {} map area(s).",
            self.regions.len()
        ));
        if restoring_manual {
            let supports = self
                .view
                .editor()
                .map_or(0, |editor| editor.support_points.len());
            self.reforge_editor();
            self.status = match supports {
                1 => "Restored an unfinished trail with 1 pin.".to_owned(),
                count => format!("Restored an unfinished trail with {count} pins."),
            };
        } else if initial {
            "Trail network ready. Create a trail or find candidates.".clone_into(&mut self.status);
        } else {
            "Updated trails are ready.".clone_into(&mut self.status);
        }
        self.inscribe_library();
        Ok(())
    }

    fn active_trailhead(&self) -> Option<Trailhead> {
        (self.trailhead_posture.revealed() && self.shows_search_context())
            .then_some(self.library.search().trailhead)
            .flatten()
    }

    fn save_focused_candidate(&mut self) {
        let Some(Focus::Candidate { identity }) = self.view.focus().cloned() else {
            return;
        };
        let Some(slot) = self.candidates.as_ref().and_then(|run| run.slot(identity)) else {
            return;
        };
        let Some(route) = self
            .candidates
            .as_ref()
            .and_then(|run| run.routes.get(slot))
            .cloned()
        else {
            return;
        };
        let design = self
            .candidates
            .as_ref()
            .and_then(|run| run.designs.get(slot))
            .map(|design| design.as_ref().clone());
        let Some(graph) = self.sinew.as_ref().map(|sinew| &sinew.graph) else {
            return;
        };
        let result = if let Some(design) = design {
            self.library.promote_design(graph, &route, &design)
        } else {
            self.library.promote(graph, &route)
        };
        match result {
            Ok(id) => {
                self.enter_focus(Focus::Saved(id));
                self.reconcile_saved_projections();
                self.inscribe_library();
                "Trail saved to the project.".clone_into(&mut self.status);
            }
            Err(err) => self.status = format!("Could not save this trail: {err:#}"),
        }
    }

    fn focus_design(&self) -> Option<Trail> {
        match self.view.focus() {
            Some(Focus::Candidate { identity }) => self
                .candidates
                .as_ref()
                .and_then(|run| run.slot(*identity).and_then(|slot| run.designs.get(slot)))
                .map(|design| design.as_ref().clone()),
            Some(Focus::Saved(id)) => self.library.trail(id).and_then(SavedTrail::design),
            None => None,
        }
    }

    fn delete_focused_trail(&mut self) {
        let Some(Focus::Saved(id)) = self.view.focus().cloned() else {
            return;
        };
        if self.library.remove_trail(&id) {
            self.reconcile_saved_projections();
            self.rename = None;
            self.delete_confirmation = None;
            self.leave_focus();
            self.inscribe_library();
            "Trail deleted from the project.".clone_into(&mut self.status);
        }
    }

    fn focus_summary(&self) -> Option<(String, RouteMetrics)> {
        match self.view.focus() {
            Some(Focus::Candidate { identity }) => self
                .candidates
                .as_ref()
                .and_then(|run| run.slot(*identity).and_then(|slot| run.routes.get(slot)))
                .map(|route| (route.name.clone(), route.metrics.clone())),
            Some(Focus::Saved(id)) => self
                .library
                .trail(id)
                .map(|trail| (trail.name.clone(), trail.metrics.clone())),
            None => None,
        }
    }

    fn trail_summary(&self) -> Option<(String, Option<RouteMetrics>)> {
        match &self.view {
            WorkbenchView::Edit(editor) => Some((
                editor.name.clone(),
                editor
                    .current()
                    .map(|realization| realization.route.metrics.clone()),
            )),
            WorkbenchView::Focus(_) => self
                .focus_summary()
                .map(|(name, metrics)| (name, Some(metrics))),
            WorkbenchView::Browse => None,
        }
    }

    fn trail_standing(&self) -> Option<TrailStanding> {
        let WorkbenchView::Edit(editor) = &self.view else {
            return self.focus_standing();
        };
        let realization = editor.current()?;
        let graph = realization.graph();
        map::frailest_standing(
            realization
                .route
                .edges
                .iter()
                .map(|edge| graph.edges[edge.0].attr.standing),
        )
    }

    fn focus_standing(&self) -> Option<TrailStanding> {
        match self.view.focus() {
            Some(Focus::Candidate { identity }) => self
                .candidates
                .as_ref()
                .and_then(|run| run.slot(*identity).and_then(|slot| run.routes.get(slot)))
                .and_then(|route| {
                    let graph = &self.sinew.as_ref()?.graph;
                    map::frailest_standing(
                        route
                            .edges
                            .iter()
                            .map(|edge| graph.edges[edge.0].attr.standing),
                    )
                }),
            Some(Focus::Saved(id)) => self.library.trail(id).and_then(|trail| {
                map::frailest_standing(trail.legs.iter().map(|leg| leg.standing))
            }),
            None => None,
        }
    }

    fn has_profile(&self) -> bool {
        match self.view.focus() {
            Some(Focus::Candidate { identity }) => self
                .candidates
                .as_ref()
                .and_then(|run| run.slot(*identity).and_then(|slot| run.profiles.get(slot)))
                .is_some_and(Option::is_some),
            Some(Focus::Saved(id)) => self
                .saved_projections
                .get(id)
                .and_then(Option::as_ref)
                .is_some_and(|projection| projection.profile.is_some()),
            None => false,
        }
    }

    fn enter_focus(&mut self, focus: Focus) {
        self.delete_confirmation = None;
        self.focus_frame.push(self.viewport);
        self.fit = match &focus {
            Focus::Candidate { identity } => Fit::Candidate {
                identity: *identity,
            },
            Focus::Saved(id) => Fit::Saved(id.clone()),
        };
        self.view = WorkbenchView::Focus(focus);
        self.panel_activation = Some(InspectorPanel::TrailDetails);
    }

    fn leave_focus(&mut self) {
        if !matches!(self.view, WorkbenchView::Focus(_)) {
            return;
        }
        self.view = WorkbenchView::Browse;
        self.delete_confirmation = None;
        if let Some(viewport) = self.focus_frame.pop() {
            self.viewport = viewport;
        }
        self.fit = Fit::None;
    }

    fn dissolve_focus(&mut self) {
        if matches!(self.view, WorkbenchView::Focus(_)) {
            self.view = WorkbenchView::Browse;
            self.delete_confirmation = None;
            self.focus_frame = FocusFrame::default();
            self.fit = Fit::None;
        }
    }

    fn take_keys(&mut self, ctx: &egui::Context) {
        if ctx.text_edit_focused() || ctx.memory(|memory| memory.top_modal_layer().is_some()) {
            return;
        }
        let widget_focused = ctx.memory(|memory| memory.focused().is_some());
        let find = !widget_focused
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        if find {
            let search_open = self.panel_folds.get("search").copied().unwrap_or(true);
            if search_open
                && self.sinew.is_some()
                && !self.view.is_editing()
                && !self.forge_phase.active()
            {
                self.strike();
            }
            return;
        }
        let escape =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if escape {
            let _handled = self.take_escape();
        }
    }

    fn take_escape(&mut self) -> bool {
        if self.delete_confirmation.take().is_some() {
            "Trail kept.".clone_into(&mut self.status);
        } else if self.view.focus().is_some() {
            self.leave_focus();
        } else if self.forge_phase.active() {
            self.stop_search();
        } else if self.region_draft.active() {
            self.region_draft.disarm();
        } else if self.area_handles.captured() {
            self.area_handles.cancel();
        } else if self.boundary_draft.active() {
            self.boundary_draft.disarm();
        } else if self.trailhead_drag.is_some() {
            self.trailhead_drag = None;
        } else if self.trailhead_posture.placing() {
            self.trailhead_posture = TrailheadPosture::Revealed;
        } else {
            return false;
        }
        true
    }

    fn mark_library_dirty(&mut self) {
        self.dirty_state.library = true;
        self.state_scribe.mark();
    }

    fn reconcile_saved_projections(&mut self) {
        self.reconcile_latched_saved();
        self.saved_projections
            .retain(|id, _| self.library.trail(id).is_some());
        self.projection_forge.next = 0;
        self.projection_forge
            .fill(self.library.trails(), &mut self.saved_projections);
    }

    fn reconcile_latched_saved(&mut self) {
        self.latched_saved
            .retain(|id| self.library.trail(id).is_some());
    }

    fn set_saved_latch(&mut self, id: TrailId, latched: bool) {
        self.latched_saved.retain(|candidate| candidate != &id);
        if latched && self.library.trail(&id).is_some() {
            self.latched_saved.push(id);
        }
    }

    fn absorb_saved_projections(&mut self, ctx: &egui::Context, drain: &mut Drain) {
        while let Some((trail, projection)) = drain.receive(&self.projection_forge.events) {
            // Identical geometry can be saved again with updated surface or
            // standing. Only the snapshot still owned by the library may publish.
            if self
                .library
                .trail(&trail.id)
                .is_some_and(|live| Arc::ptr_eq(&live.legs, &trail.legs))
            {
                let _pending = self.saved_projections.insert(trail.id, Some(projection));
            }
        }
        self.projection_forge
            .fill(self.library.trails(), &mut self.saved_projections);
        if !self.projection_forge.events.is_empty() {
            ctx.request_repaint();
        }
    }

    fn begin_export(&mut self, id: &TrailId) {
        if self.exporting.is_some() {
            "A trail export is already running.".clone_into(&mut self.status);
            return;
        }
        let Some(trail) = self.library.trail(id).cloned() else {
            return;
        };
        let suggested = suggested_filename(&trail.name);
        #[cfg(feature = "egui-test")]
        let destination = std::env::var_os("TRAILGEN_ACCEPTANCE_EXPORT_PATH")
            .map(PathBuf::from)
            .or_else(|| {
                rfd::FileDialog::new()
                    .set_title("Export saved trail")
                    .add_filter("GPS Exchange Format", &["gpx"])
                    .set_file_name(&suggested)
                    .save_file()
            });
        #[cfg(not(feature = "egui-test"))]
        let destination = rfd::FileDialog::new()
            .set_title("Export saved trail")
            .add_filter("GPS Exchange Format", &["gpx"])
            .set_file_name(&suggested)
            .save_file();
        let Some(destination) = destination else {
            return;
        };
        self.last_exported = None;
        self.status = format!("Exporting {}…", trail.name);
        self.exporting = Some(trail.name.clone());
        if let Err(error) = self.export_forge.strike(ExportJob { trail, destination }) {
            self.exporting = None;
            self.status = format!("Could not export that trail: {error:#}");
        }
    }

    fn absorb_export_events(&mut self, ctx: &egui::Context, drain: &mut Drain) {
        while let Some(event) = drain.receive(self.export_forge.events()) {
            self.exporting = None;
            match event {
                ExportEvent::Written { id, destination } => {
                    self.last_exported = Some(id);
                    self.status = format!("Trail exported to {}.", destination.display());
                }
                ExportEvent::Fault(fault) => {
                    self.last_exported = None;
                    self.status = format!("Could not export that trail: {fault}");
                }
            }
        }
        if !self.export_forge.events().is_empty() {
            ctx.request_repaint();
        }
    }

    fn inscribe_library(&mut self) {
        self.dirty_state.library = true;
        let state = self.durable_state();
        match self.state_scribe.submit(state.clone()) {
            Ok(sequence) => self.accept_submission(sequence, state),
            Err(error) => {
                self.status = format!("Could not submit the trail library: {error:#}");
            }
        }
    }

    fn snapshot(&self) -> SessionState {
        let viewport = match &self.view {
            WorkbenchView::Edit(editor) if editor.return_to.focus.is_none() => {
                editor.return_to.viewport
            }
            WorkbenchView::Browse | WorkbenchView::Focus(_) | WorkbenchView::Edit(_) => {
                self.focus_frame.base(self.viewport)
            }
        };
        let manual_draft = self.view.editor().and_then(|editor| {
            if !matches!(editor.origin, EditorOrigin::New) {
                return None;
            }
            let sketch = editor.durable_sketch();
            (!sketch.support_points.is_empty()).then(|| ManualDraft {
                name: editor.name.clone(),
                shape: sketch.shape,
                support_points: sketch.support_points,
                viewport: self.viewport,
            })
        });
        SessionState {
            project: self.root.clone(),
            viewport: Some(viewport),
            manual_draft,
            panel_folds: self.panel_folds.clone(),
            inspector_scroll: self.inspector_scroll,
            sort: self.sort,
            trail_coloring: self.trail_coloring,
        }
    }

    fn observe_persistence(&mut self) {
        let current = self.snapshot();
        if current != self.observed_session_state {
            self.observed_session_state = current;
            self.dirty_state.session_state = true;
            self.state_scribe.mark();
        }
    }

    fn durable_state(&self) -> DurableState {
        DurableState {
            library: self.dirty_state.library.then(|| self.library.clone()),
            session_state: self
                .dirty_state
                .session_state
                .then(|| self.observed_session_state.clone()),
        }
    }

    fn accept_submission(&mut self, sequence: u64, state: DurableState) {
        if state.library.is_some() {
            self.dirty_state.library = false;
        }
        if state.session_state.is_some() {
            self.dirty_state.session_state = false;
        }
        self.pending_state = Some((sequence, state));
    }

    fn absorb_persistence(&mut self) {
        let Some(outcome) = self.state_scribe.take_outcome() else {
            return;
        };
        let sequence = match &outcome {
            ScribeOutcome::Saved { sequence } | ScribeOutcome::Fault { sequence, .. } => *sequence,
        };
        let Some((_, state)) = self
            .pending_state
            .take_if(|(pending, _)| *pending == sequence)
        else {
            return;
        };
        match outcome {
            ScribeOutcome::Saved { .. } => {}
            ScribeOutcome::Fault { message, .. } => {
                self.dirty_state.library |= state.library.is_some();
                self.dirty_state.session_state |= state.session_state.is_some();
                self.status = format!("Could not save project state: {message}");
            }
        }
    }
}

fn trail_name_is_valid(name: &str) -> bool {
    validate_trail_name(name).is_ok()
}

fn search_progress_text(progress: SearchProgress) -> String {
    let percent = (progress.explored.saturating_mul(100) / progress.limit.max(1)).min(100);
    match progress.stage {
        SearchStage::Preparing if progress.limit > 0 => {
            format!("Preparing search area · {percent}%")
        }
        SearchStage::Preparing => "Preparing search area".to_owned(),
        SearchStage::Exploring => {
            format!(
                "Searching · {percent}% · {} candidates",
                progress.candidates
            )
        }
        SearchStage::Ranking => format!("Ranking · {} candidates", progress.candidates),
    }
}

#[cfg(feature = "egui-test")]
const fn contract_route_shape(shape: RouteShape) -> trailgen_contract::RouteShape {
    match shape {
        RouteShape::Loop => trailgen_contract::RouteShape::Loop,
        RouteShape::OutAndBack => trailgen_contract::RouteShape::OutAndBack,
        RouteShape::FigureEight => trailgen_contract::RouteShape::FigureEight,
        RouteShape::Open => trailgen_contract::RouteShape::Open,
    }
}

fn gallery_empty(ui: &egui::Ui, message: &str) {
    let _empty = ui.painter().text(
        ui.available_rect_before_wrap().center(),
        egui::Align2::CENTER_CENTER,
        message,
        chrome::spatial_font(ui.ctx(), 13.0, egui::FontFamily::Monospace),
        chrome::MUTED,
    );
}

fn coordinate_text(coord: Coord) -> String {
    format!("{:.7}, {:.7}", coord.lat, coord.lon)
}

fn duration(duration: Duration) -> String {
    if duration.as_secs() > 0 {
        format!("{:.2} s", duration.as_secs_f64())
    } else {
        format!("{} ms", duration.as_millis())
    }
}

impl Drop for TrailApp {
    fn drop(&mut self) {
        let state = DurableState {
            library: Some(self.library.clone()),
            session_state: Some(self.snapshot()),
        };
        if let Err(error) = self.state_scribe.flush(state) {
            eprintln!("could not save trailgen project state: {error:#}");
        }
    }
}

pub fn forge_water() -> Surface {
    let mut water = Surface::new(Wetness::Wet);
    let (chemistry, agitation) = water.laboratory_mut();
    chemistry.refract_px = 0.22;
    chemistry.meniscus_px = 0.42;
    chemistry.ior_spread = 0.09;
    chemistry.bulge_px = 1.8;
    chemistry.source_gain = 12.0;
    agitation.enter_impulse = 0.14;
    agitation.exit_impulse = 0.08;
    agitation.click_impulse = 0.34;
    agitation.scroll_coupling = 0.0035;
    agitation.pond_impulse = 0.24;
    water
}
