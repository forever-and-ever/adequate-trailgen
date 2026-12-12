use super::{
    AreaRenameDraft, CorpusForge, CorpusTask, EditorNameAction, EditorOrigin, Fit, Focus,
    ForgePhase, RenameDraft, SHAPES, TrailApp, TrailEditor, TrailheadPosture, search_progress_text,
    trail_name_is_valid,
};
use crate::{
    chrome,
    civic_area::{AddOutcome, CivicKey, CivicRowState},
    commands::{self, Edict},
    configuration::{BASE_PACE_SETTING, BasePace},
    gallery::{self, TrailSort},
    lexicon::{ExplainedText, Glosses},
    library::{SavedTrail, SearchRecipe, TrailId},
    map, readout,
    trail_data::Mutation as TrailDataMutation,
};
use brass_poolrooms::water::Surface;
use egui::{Color32, RichText, Stroke, vec2};
use eternalist_apps::{
    ApplicationHeader,
    commands::CommandDispatch,
    panel_navigation::{PanelFrame, PanelNavigator},
    settings::SettingsSheet,
};
use std::time::Duration;
use trailgen_contract::Target;
#[cfg(feature = "egui-test")]
use trailgen_contract::TargetClass;
use trailgen_core::{Coord, RouteShape, SearchProgress, SearchStage, TrailStanding};

enum AreaRenameAction {
    Begin(String),
    Commit,
    Cancel,
}

enum AreaRowAction {
    Remove(egui::Rect),
    Rename,
}

#[derive(Clone, Copy, Default)]
struct SearchEdit {
    changed: bool,
    submitted: bool,
}

#[derive(Clone, Copy)]
enum MeasureKind {
    Distance,
    MovingTime,
    Climb,
}

impl MeasureKind {
    const fn label(self) -> &'static str {
        match self {
            Self::Distance => "DISTANCE · KM",
            Self::MovingTime => "MOVING TIME · H",
            Self::Climb => "CLIMB · M",
        }
    }

    const fn glosses(self) -> Glosses {
        match self {
            Self::MovingTime => Glosses::MOVING_TIME,
            Self::Distance | Self::Climb => Glosses::NONE,
        }
    }
}

impl SearchEdit {
    const fn merge(self, other: Self) -> Self {
        Self {
            changed: self.changed || other.changed,
            submitted: self.submitted || other.submitted,
        }
    }
}

enum TrailAction {
    New,
    DismissCandidate,
    SaveCandidate,
    Edit(egui::Rect),
    EditAndRename,
    RequestDelete,
    ConfirmDelete,
    CancelDelete,
    DiscardEdit,
    SaveEdit,
    UndoEdit,
    RedoEdit,
}

enum RenameAction {
    Begin(TrailId, egui::Rect),
    Commit,
    Cancel,
}

enum CivicRowAction {
    Fit(CivicKey, egui::Rect),
    Retry(usize, egui::Rect),
    Remove(usize, egui::Rect),
}

impl TrailApp {
    pub(super) fn inspector(
        &mut self,
        ui: &mut egui::Ui,
        navigator: &mut PanelNavigator,
        settings: &mut SettingsSheet,
        settings_attention: bool,
    ) {
        let _header = ApplicationHeader::new("TRAILGEN")
            .settings_attention(settings_attention)
            .show(ui, &mut self.guide, settings, &mut self.water);
        ui.add_space(5.0);
        let mut panels = navigator.frame(ui.ctx());
        if let Some(panel) = self.panel_activation.take() {
            panels.activate(ui, panel.salt());
        }
        self.panel(
            &mut panels,
            ui,
            "projects",
            "projects",
            true,
            Self::projects_panel,
        );
        self.panel(
            &mut panels,
            ui,
            "library",
            "saved trails",
            true,
            Self::library_panel,
        );
        self.panel(
            &mut panels,
            ui,
            "trail-details",
            "trail details",
            true,
            Self::trail_details_panel,
        );
        self.panel(
            &mut panels,
            ui,
            "search",
            "trail finder",
            true,
            Self::search_panel,
        );
        self.panel(
            &mut panels,
            ui,
            "calibration",
            "calibration",
            true,
            Self::calibration_panel,
        );
        self.panel(
            &mut panels,
            ui,
            "areas",
            "map areas",
            true,
            Self::area_panel,
        );
        self.panel(
            &mut panels,
            ui,
            "overlays",
            "overlays",
            true,
            Self::civic_panel,
        );
    }

    fn projects_panel(&mut self, ui: &mut egui::Ui) {
        let _name = ui.label(chrome::eyebrow(self.name.to_ascii_uppercase()));
        ui.add_space(4.0);
        let spec = commands::canon().spec(Edict::OpenProjects);
        let projects = ui
            .add_enabled(
                !self.view.is_editing(),
                chrome::command_spec_button(ui, spec, false)
                    .min_size(vec2(ui.available_width(), 27.0)),
            )
            .on_hover_text(format!(
                "{} · {}",
                spec.detail(),
                commands::canon().shortcuts(Edict::OpenProjects)[0].label(ui.ctx())
            ))
            .on_disabled_hover_text("Save or discard the trail edit first.");
        chrome::tension(ui, &projects);
        if chrome::exact_activation(ui, &projects) {
            self.apply_edict(CommandDispatch::Invoke(Edict::OpenProjects));
            self.water.click(projects.rect);
        }
    }

    fn calibration_panel(&mut self, ui: &mut egui::Ui) {
        let label = ui.label(chrome::eyebrow(format!(
            "{} · KM/H",
            BASE_PACE_SETTING.name()
        )));
        let _label = Glosses::BASE_PACE.explain(label);
        let mut kmh = self.base_pace.kmh();
        let pace = ui.add(
            egui::DragValue::new(&mut kmh)
                .suffix(" KM/H")
                .range(0.5..=15.0)
                .speed(0.1)
                .max_decimals(1),
        );
        crate::witness::anchor(ui, Target::BasePace, pace.rect);
        let changed = pace.changed();
        let _pace = Glosses::BASE_PACE.explain(pace);
        if changed {
            self.pending_base_pace = BasePace::from_control(kmh);
        }
    }

    fn civic_panel(&mut self, ui: &mut egui::Ui) {
        self.civic_completion(ui);
        ui.add_space(5.0);
        let _count = chrome::note(ui, format!("{} ACTIVE", self.civic.rows().len()));
        if let Some(action) = self.civic_rows(ui) {
            self.apply_civic_row_action(action);
        }
    }

    fn civic_completion(&mut self, ui: &mut egui::Ui) {
        let before = self.civic.query().to_owned();
        let entry = ui.add(
            egui::TextEdit::singleline(self.civic.query_mut())
                .font(egui::TextStyle::Monospace)
                .hint_text("city or borough…")
                .desired_width(ui.available_width()),
        );
        crate::witness::anchor(ui, Target::CivicSearch, entry.rect);
        if let Some(wake) = chrome::text_wake(ui, &entry, &before, self.civic.query()) {
            self.water.text(wake);
        }
        if self.civic.query() != before {
            let anchor = self.civic_project_anchor();
            self.civic.lookup(anchor);
        }
        let owns_keys = entry.has_focus() || !ui.ctx().text_edit_focused();
        let suggestions_open = !self.civic.suggestions().is_empty();
        if suggestions_open
            && owns_keys
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab))
        {
            self.civic.cycle_suggestion(true);
        } else if suggestions_open
            && owns_keys
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Tab))
        {
            self.civic.cycle_suggestion(false);
        }
        if suggestions_open
            && owns_keys
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.civic.dismiss_suggestions();
        }
        let accepted_by_key = suggestions_open
            && owns_keys
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let mut accepted = accepted_by_key
            .then(|| self.civic.selected_suggestion())
            .flatten();
        let suggestions = self.civic.suggestions();
        let mut hovered = None;
        let selected = self.civic.suggestion_pick();
        if !suggestions.is_empty() {
            ui.add_space(3.0);
            let _suggestions = ui.horizontal_wrapped(|ui| {
                for (slot, suggestion) in suggestions.iter().enumerate() {
                    let picked = slot == selected;
                    let cursor = if picked { "▸ " } else { "" };
                    let response = chrome::complete_chip(
                        ui,
                        RichText::new(format!("{cursor}{}", suggestion.caption())),
                        picked,
                    );
                    crate::witness::anchor(ui, Target::CivicSuggestion(slot), response.rect);
                    if response.hovered() {
                        hovered = Some(slot);
                    }
                    if response.clicked() {
                        accepted = Some(suggestion.clone());
                    }
                }
            });
        }
        if let Some(slot) = hovered {
            self.civic.set_suggestion_pick(slot);
        }
        if let Some(record) = accepted {
            if self.offline {
                "Reconnect to add a civic boundary.".clone_into(&mut self.status);
            } else {
                let name = record.name.clone();
                match self.civic.add(record) {
                    AddOutcome::Added(_) => {}
                    AddOutcome::Existing(_) => {
                        self.status = format!("{name} is already active.");
                    }
                }
            }
        }
    }

    fn civic_rows(&self, ui: &mut egui::Ui) -> Option<CivicRowAction> {
        let mut action = None;
        for (slot, row) in self.civic.rows().iter().enumerate() {
            let key = row.record.key.clone();
            let caption = row.record.caption();
            match &row.state {
                CivicRowState::Ready(_) => {
                    let _row = ui.horizontal(|ui| {
                        let width = (ui.available_width() - 61.0).max(72.0);
                        let area =
                            ui.add_sized([width, 27.0], chrome::command_button(caption, false));
                        crate::witness::anchor(ui, Target::CivicArea(slot), area.rect);
                        if area.clicked() {
                            action = Some(CivicRowAction::Fit(key, area.rect));
                        }
                        let remove = chrome::command(ui, "REMOVE", false);
                        crate::witness::anchor(ui, Target::CivicRemove(slot), remove.rect);
                        if remove.clicked() {
                            action = Some(CivicRowAction::Remove(slot, remove.rect));
                        }
                    });
                }
                CivicRowState::Preparing => {
                    let area = ui.add_enabled(
                        false,
                        chrome::command_button(caption, false)
                            .min_size(vec2(ui.available_width(), 27.0)),
                    );
                    crate::witness::anchor(ui, Target::CivicArea(slot), area.rect);
                    let _state = chrome::note(ui, "PREPARING BOUNDARY…");
                }
                CivicRowState::Fault(fault) => {
                    let area = ui.add_enabled(
                        false,
                        chrome::command_button(caption, false)
                            .min_size(vec2(ui.available_width(), 27.0)),
                    );
                    crate::witness::anchor(ui, Target::CivicArea(slot), area.rect);
                    let _fault = chrome::note(ui, fault.to_ascii_uppercase());
                    let _commands = ui.horizontal(|ui| {
                        let retry = chrome::command(ui, "RETRY", false);
                        crate::witness::anchor(ui, Target::CivicRetry(slot), retry.rect);
                        if retry.clicked() {
                            action = Some(CivicRowAction::Retry(slot, retry.rect));
                        }
                        let remove = chrome::command(ui, "REMOVE", false);
                        crate::witness::anchor(ui, Target::CivicRemove(slot), remove.rect);
                        if remove.clicked() {
                            action = Some(CivicRowAction::Remove(slot, remove.rect));
                        }
                    });
                }
            }
            ui.add_space(3.0);
        }
        action
    }

    fn apply_civic_row_action(&mut self, action: CivicRowAction) {
        match action {
            CivicRowAction::Fit(key, rect) => {
                self.fit = Fit::Civic(key);
                self.water.click(rect);
            }
            CivicRowAction::Retry(slot, rect) => {
                self.civic.retry(slot);
                self.water.click(rect);
            }
            CivicRowAction::Remove(slot, rect) => {
                if let Some(record) = self.civic.remove(slot) {
                    self.status = format!("Removed {} boundary.", record.name);
                }
                self.water.click(rect);
            }
        }
    }

    fn civic_project_anchor(&self) -> Coord {
        if self.regions.is_empty() {
            let [lon, lat] = self.viewport.center.lon_lat();
            return Coord::new(lon, lat);
        }
        let count = self.regions.len() as f64;
        let (lon, lat) = self.regions.iter().fold((0.0, 0.0), |(lon, lat), region| {
            (
                (region.bounds.west + region.bounds.east).mul_add(0.5, lon),
                (region.bounds.south + region.bounds.north).mul_add(0.5, lat),
            )
        });
        Coord::new(lon / count, lat / count)
    }

    fn panel(
        &mut self,
        panels: &mut PanelFrame<'_>,
        ui: &mut egui::Ui,
        id: &'static str,
        title: &'static str,
        open: bool,
        body: fn(&mut Self, &mut egui::Ui),
    ) {
        let open = self.panel_folds.get(id).copied().unwrap_or(open);
        let section = panels.panel(ui, id, title, open, |ui| body(self, ui));
        crate::witness::response(ui, Target::Panel(id), &section.header);
        if let Some(wake) = section.wake.as_ref() {
            let _prior = self
                .panel_folds
                .insert(id.to_owned(), matches!(wake.flux, chrome::FoldFlux::Open));
        }
        self.water.fold(section.wake);
    }

    fn search_panel(&mut self, ui: &mut egui::Ui) {
        let editing = self.view.is_editing();
        if editing {
            let _lock = chrome::note(ui, "SAVE OR DISCARD THE TRAIL EDIT TO USE FINDER");
            ui.add_space(5.0);
        }
        let _locked = ui.add_enabled_ui(!editing, |ui| self.search_panel_body(ui));
    }

    fn search_panel_body(&mut self, ui: &mut egui::Ui) {
        let striking = self.forge_phase.active();
        let mut recipe = self.library.search().clone();
        let original = recipe.clone();

        self.trailhead_editor(ui, &mut recipe);
        self.search_boundary_editor(ui, &mut recipe);
        let recipe_edit = self.search_recipe_editor(ui, &mut recipe);
        let trailhead_missing = recipe.trailhead.is_none();

        if recipe_edit.changed || recipe != original {
            *self.library.search_mut() = recipe;
            self.mark_library_dirty();
            self.schedule_revision();
        }

        if self.shows_search_context() && self.candidates.is_some() {
            let _edicts = chrome::note(
                ui,
                format!(
                    "{} REQUIRED · {} EXCLUDED",
                    self.edicts.required_count(),
                    self.edicts.forbidden_count()
                ),
            );
            let _help = chrome::note(ui, "CLICK TRAIL TO REQUIRE · SHIFT+CLICK TO EXCLUDE");
        }

        ui.add_space(6.0);
        if let Some(progress) = self.forge_phase.progress() {
            search_progress(ui, progress);
            ui.add_space(4.0);
        }
        if self.armament_retry(ui) {
            return;
        }
        let validation = self.search_validation();
        let stopping = matches!(
            self.forge_phase,
            ForgePhase::Striking { stopping: true, .. }
        );
        let edict = if striking {
            Edict::StopSearch
        } else {
            Edict::FindTrails
        };
        let spec = commands::canon().spec(edict);
        let find = ui.add_enabled(
            if striking {
                !stopping
            } else {
                validation.is_none()
            },
            if stopping {
                chrome::command_button("STOPPING…", true)
            } else {
                chrome::command_spec_button(ui, spec, striking || validation.is_none())
            }
            .min_size(vec2(ui.available_width(), 36.0)),
        );
        let find = match (striking, validation.as_deref()) {
            (false, Some(fault)) => find.on_disabled_hover_text(fault),
            (true, _) => find.on_hover_text("Stop this search and keep its candidates · Esc"),
            (false, None) => find.on_hover_text("Find trails with this recipe · Enter"),
        };
        crate::witness::anchor(
            ui,
            if striking { Target::Stop } else { Target::Find },
            find.rect,
        );
        chrome::tension(ui, &find);
        if !striking && trailhead_missing {
            let _reason = chrome::note(ui, "PLACE A TRAILHEAD TO ENABLE SEARCH");
        }
        let activated = chrome::exact_activation(ui, &find);
        if activated && striking {
            self.stop_search();
            self.water.thwack(find.rect, 0.7);
        } else if !striking && (activated || recipe_edit.submitted) {
            self.activate_search(validation.as_deref(), find.rect);
        }
        self.result_ordering(ui);
    }

    fn activate_search(&mut self, fault: Option<&str>, button: egui::Rect) {
        if let Some(fault) = fault {
            self.status = format!("Could not find trails: {fault}");
        } else {
            self.strike();
            self.water.thwack(button, 0.7);
        }
    }

    fn retry_armament(&mut self, ctx: &egui::Context) {
        match CorpusForge::spawn(
            ctx,
            self.root.clone(),
            self.library.legacy_routes_pending(),
            self.offline,
        ) {
            Ok(forge) => {
                self.corpus = Some(CorpusTask::Preparing(forge));
                self.trail_data_status = Some("Preparing trail network…".to_owned());
                "Preparing trail network…".clone_into(&mut self.status);
            }
            Err(err) => self.status = format!("Could not prepare trail network: {err:#}"),
        }
    }

    fn armament_retry(&mut self, ui: &mut egui::Ui) -> bool {
        if self.sinew.is_some() || self.corpus.is_some() {
            return false;
        }
        let retry = ui
            .add(
                chrome::command_button("RETRY TRAIL NETWORK", true)
                    .min_size(vec2(ui.available_width(), 36.0)),
            )
            .on_hover_text("Prepare this project's trail network again");
        chrome::tension(ui, &retry);
        if retry.clicked() {
            self.retry_armament(ui.ctx());
            self.water.click(retry.rect);
        }
        true
    }

    fn trailhead_editor(&mut self, ui: &mut egui::Ui, recipe: &mut SearchRecipe) {
        let _trailhead = ui.label(chrome::eyebrow("TRAILHEAD"));
        let _trailhead_row = ui.horizontal(|ui| {
            let placing = self.trailhead_posture.placing();
            let place = ui.add_enabled(
                self.sinew.is_some(),
                chrome::command_button(
                    if placing {
                        "CANCEL"
                    } else if recipe.trailhead.is_some() {
                        "MOVE ON MAP"
                    } else {
                        "PLACE ON MAP"
                    },
                    placing,
                )
                .min_size(vec2(
                    if recipe.trailhead.is_some() {
                        139.0
                    } else {
                        184.0
                    },
                    27.0,
                )),
            );
            let place = if self.sinew.is_none() {
                place.on_disabled_hover_text("Wait for the trail network to finish preparing")
            } else if placing {
                place.on_hover_text("Cancel trailhead placement · Esc")
            } else {
                place.on_hover_text("Arm the map, then click a trail")
            };
            crate::witness::anchor(ui, Target::TrailheadPlacement, place.rect);
            chrome::tension(ui, &place);
            if place.clicked() {
                self.trailhead_posture = if placing {
                    TrailheadPosture::Revealed
                } else {
                    TrailheadPosture::Placing
                };
                self.trailhead_drag = None;
                if self.trailhead_posture.placing() {
                    self.region_draft.disarm();
                    self.boundary_draft.disarm();
                    self.dissolve_focus();
                }
                self.water.click(place.rect);
            }
            if recipe.trailhead.is_some() {
                let clear =
                    ui.add(chrome::command_button("CLEAR", false).min_size(vec2(48.0, 27.0)));
                if clear.clicked() {
                    recipe.trailhead = None;
                    self.trailhead_posture = TrailheadPosture::Concealed;
                    self.trailhead_drag = None;
                    self.water.click(clear.rect);
                }
            }
        });
        let _set = chrome::note(
            ui,
            if recipe.trailhead.is_some() {
                "TRAILHEAD SET · DRAG PIN OR CHOOSE MOVE ON MAP"
            } else {
                "CHOOSE PLACE ON MAP, THEN CLICK A TRAIL"
            },
        );
    }

    fn search_boundary_editor(&mut self, ui: &mut egui::Ui, recipe: &mut SearchRecipe) {
        ui.add_space(5.0);
        let _boundary = ui.label(chrome::eyebrow("SEARCH AREA"));
        let _boundary_row = ui.horizontal(|ui| {
            let drawing = self.boundary_draft.active();
            let draw = ui.add(
                chrome::command_button(
                    if drawing {
                        "CANCEL DRAWING"
                    } else if recipe.boundary.is_some() {
                        "REDRAW ON MAP"
                    } else {
                        "DRAW ON MAP"
                    },
                    drawing,
                )
                .min_size(vec2(
                    if recipe.boundary.is_some() {
                        139.0
                    } else {
                        184.0
                    },
                    27.0,
                )),
            );
            let draw = if drawing {
                draw.on_hover_text("Cancel drawing this search boundary · Esc")
            } else {
                draw
            };
            crate::witness::anchor(ui, Target::Boundary, draw.rect);
            chrome::tension(ui, &draw);
            if draw.clicked() {
                if drawing {
                    self.boundary_draft.disarm();
                } else {
                    self.boundary_draft.arm();
                    self.region_draft.disarm();
                    self.trailhead_posture = self.trailhead_posture.disarm();
                    self.trailhead_drag = None;
                    self.dissolve_focus();
                }
                self.water.click(draw.rect);
            }
            if recipe.boundary.is_some() {
                let clear =
                    ui.add(chrome::command_button("CLEAR", false).min_size(vec2(48.0, 27.0)));
                if clear.clicked() {
                    recipe.boundary = None;
                    self.boundary_draft.disarm();
                    self.water.click(clear.rect);
                }
            }
        });
        let _state = chrome::note(
            ui,
            if recipe.boundary.is_some() {
                "ROUTES STAY INSIDE THE SEARCH BOUNDARY"
            } else {
                "NO SEARCH-AREA LIMIT"
            },
        );
    }

    fn search_recipe_editor(&mut self, ui: &mut egui::Ui, recipe: &mut SearchRecipe) -> SearchEdit {
        ui.add_space(5.0);
        let distance = distance_range(ui, &mut recipe.distance_m.min, &mut recipe.distance_m.max);
        let moving_time = moving_time_range(
            ui,
            &mut recipe.moving_time_s.min,
            &mut recipe.moving_time_s.max,
        );
        let climb = measure_range(
            ui,
            MeasureKind::Climb,
            &mut recipe.climb_m.min,
            &mut recipe.climb_m.max,
            10.0,
            [None, None],
        );
        let load_label = ui.label(chrome::eyebrow("LOWER-LIMB LOAD · FGJW KM"));
        let _load_label = Glosses::FGJW.explain(load_label);
        let load = ui.add(
            egui::DragValue::new(&mut recipe.lower_limb_load_km)
                .prefix("TARGET ")
                .range(0.0..=1_000.0)
                .speed(0.5)
                .max_decimals(1),
        );
        crate::witness::anchor(ui, Target::LowerLimbLoad, load.rect);
        let load_changed = load.changed();
        let load_submitted = response_submitted(ui, &load);
        let _load = Glosses::FGJW.explain(load);
        let load_edit = SearchEdit {
            changed: load_changed,
            submitted: load_submitted,
        };
        let _shape = ui.label(chrome::eyebrow("SHAPE"));
        let mut shape_changed = false;
        let _shapes = ui.horizontal_wrapped(|ui| {
            for (shape, label) in SHAPES {
                let response = chrome::command(ui, label, recipe.shape == shape);
                if response.clicked() && recipe.shape != shape {
                    recipe.shape = shape;
                    shape_changed = true;
                    self.water.select(response.rect);
                }
            }
        });
        distance
            .merge(moving_time)
            .merge(climb)
            .merge(load_edit)
            .merge(SearchEdit {
                changed: shape_changed,
                submitted: false,
            })
    }

    fn editor_context(&mut self, ui: &mut egui::Ui) {
        let Some(editor) = self.view.editor() else {
            return;
        };
        let count = editor.support_points.len();
        let realizing = editor.realizing.is_some();
        let fault = editor.fault.clone();
        let notice = editor.notice.clone();
        let _mode = chrome::note(ui, format!("{count} SUPPORT POINT(S)"));
        if realizing {
            let _progress = ui.label(chrome::eyebrow("UPDATING ROUTE…"));
        }
        if let Some(fault) = fault {
            let _fault = ui.colored_label(chrome::HOT, chrome::muted(fault.message));
        } else if let Some(notice) = notice {
            let _notice = ui.colored_label(chrome::HOT, chrome::muted(notice));
        }
        ui.add_space(5.0);
        self.editor_shape_controls(ui);
    }

    fn editor_shape_controls(&mut self, ui: &mut egui::Ui) {
        let Some(editor) = self.view.editor_mut() else {
            return;
        };
        let mut looped = editor.shape == RouteShape::Loop;
        let closeable = matches!(editor.shape, RouteShape::Open | RouteShape::Loop);
        if closeable {
            let close_loop = chrome::Checkbox::new(&mut looped, "CLOSE LOOP").show(ui);
            crate::witness::anchor(ui, Target::CloseLoop, close_loop.rect);
            self.water.checkbox(&close_loop);
            if close_loop.changed() {
                if looped {
                    self.close_editor_loop();
                } else {
                    editor.checkpoint();
                    editor.shape = RouteShape::Open;
                    self.reforge_editor();
                    "Loop opened.".clone_into(&mut self.status);
                }
                looped = self
                    .view
                    .editor()
                    .is_some_and(|editor| editor.shape == RouteShape::Loop);
                ui.ctx().request_repaint();
            }
        }
        if !looped {
            return;
        }
        let ready = self.view.editor().is_some_and(TrailEditor::ready);
        let reverse = ui.add_enabled(
            ready,
            chrome::command_button("REVERSE DIRECTION", false)
                .min_size(vec2(ui.available_width(), 27.0)),
        );
        crate::witness::anchor(ui, Target::Reverse, reverse.rect);
        chrome::tension(ui, &reverse);
        if reverse.clicked() {
            self.reverse_editor();
            self.water.click(reverse.rect);
        }
    }

    fn library_panel(&mut self, ui: &mut egui::Ui) {
        let _count = chrome::note(
            ui,
            format!("{} SAVED TRAIL(S)", self.library.trails().len()),
        );
        if self.library.trails().is_empty() {
            let _empty = chrome::note(ui, "SAVE A SEARCH RESULT OR DRAW A TRAIL.");
            return;
        }

        let active = match self.view.focus() {
            Some(Focus::Saved(id)) => Some(id.clone()),
            _ => None,
        };
        let navigable = !self.view.is_editing();
        let pace = self.base_pace;
        let mut opened = None;
        let mut exported = None;
        let mut latch_changed = None;
        for (slot, trail) in self.library.trails().iter().enumerate() {
            let selected = active.as_ref() == Some(&trail.id);
            let mut latched = self.latched_saved.contains(&trail.id);
            let response = library_button(ui, trail, selected, navigable, &mut latched);
            #[cfg(feature = "egui-test")]
            if let Some(member) = TargetClass::LibraryTrail.member(trail.id.as_str()) {
                crate::witness::anchor(ui, member, response.open.rect);
            }
            crate::witness::anchor(ui, Target::SavedVisibility(slot), response.visibility.rect);
            crate::witness::anchor(ui, Target::SavedExport(slot), response.export.rect);
            self.water.monoglyph(&response.visibility);
            self.water.monoglyph(&response.export);
            if response.open.hovered()
                && let Some(projection) = self
                    .saved_projections
                    .get(&trail.id)
                    .and_then(Option::as_ref)
            {
                response.open.show_tooltip_ui(|ui| {
                    gallery::saved_preview(ui, trail, &projection.miniature, pace);
                });
            }
            let hovered = response.open.hovered() || response.visibility.hovered();
            if hovered {
                self.hovered_saved = Some(trail.id.clone());
                self.water
                    .hover(("saved-library", &trail.id), response.open.rect);
            }
            if response.open.clicked()
                || (response.open.has_focus()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter)))
            {
                opened = Some((trail.id.clone(), response.open.rect));
            }
            if response.export.clicked() {
                exported = Some(trail.id.clone());
            }
            if response.visibility.changed() {
                latch_changed = Some((trail.id.clone(), latched));
            }
            ui.add_space(3.0);
        }

        if let Some((id, latched)) = latch_changed {
            self.set_saved_latch(id, latched);
            if latched {
                "Trail shown on the map."
            } else {
                "Trail hidden from the map."
            }
            .clone_into(&mut self.status);
        }
        if let Some((id, rect)) = opened {
            let changed = !matches!(self.view.focus(), Some(Focus::Saved(active)) if active == &id);
            if changed {
                self.rename = None;
                self.enter_focus(Focus::Saved(id));
                self.water.click(rect);
                ui.ctx()
                    .request_discard("saved trail changed the workbench structure");
            }
        }
        if let Some(id) = exported {
            self.begin_export(&id);
        }
    }

    pub(super) fn begin_rename(&mut self, id: TrailId) {
        if let Some(draft) = self.rename.as_mut().filter(|draft| draft.trail == id) {
            draft.seize_focus = true;
            return;
        }
        let Some(trail) = self.library.trail(&id) else {
            return;
        };
        self.rename = Some(RenameDraft {
            trail: id,
            text: trail.name.clone(),
            seize_focus: true,
        });
    }

    fn commit_rename(&mut self) {
        let Some(draft) = self.rename.take() else {
            return;
        };
        match self.library.rename_trail(&draft.trail, &draft.text) {
            Ok(true) => {
                self.inscribe_library();
                "Trail renamed.".clone_into(&mut self.status);
            }
            Ok(false) => {}
            Err(err) => self.status = format!("Could not rename that trail: {err:#}"),
        }
    }

    fn area_panel(&mut self, ui: &mut egui::Ui) {
        let _count = chrome::note(ui, format!("{} DOWNLOADED AREA(S)", self.regions.len()));
        let mutable = self.sinew.is_some()
            && !self.view.is_editing()
            && self.corpus.is_none()
            && !self.forge_phase.active();
        let renameable = !self.view.is_editing() && (self.sinew.is_none() || self.corpus.is_none());
        self.area_picker(ui, mutable);
        if let Some((id, rect)) = self.area_rows(ui, mutable, renameable) {
            if self
                .area_rename
                .as_ref()
                .is_some_and(|draft| draft.region == id)
            {
                self.area_rename = None;
            }
            match self.strike_corpus(ui.ctx(), TrailDataMutation::Remove(id)) {
                Ok(()) => self.water.click(rect),
                Err(err) => self.status = format!("Could not remove that map area: {err:#}"),
            }
        }
        self.area_refresher(ui, mutable);
    }

    fn area_picker(&mut self, ui: &mut egui::Ui, mutable: bool) {
        let selecting = self.region_draft.active();
        let select = ui.add_enabled(
            !self.offline && mutable,
            chrome::command_button(
                if selecting {
                    "CANCEL DRAWING"
                } else {
                    "ADD MAP AREA"
                },
                selecting,
            )
            .min_size(vec2(ui.available_width(), 27.0)),
        );
        let select = if selecting {
            select.on_hover_text("Cancel drawing this map area · Esc")
        } else {
            select
        };
        crate::witness::anchor(ui, Target::AddMapArea, select.rect);
        chrome::tension(ui, &select);
        if select.clicked() {
            if selecting {
                self.region_draft.disarm();
            } else {
                self.region_draft.arm();
                self.boundary_draft.disarm();
                self.trailhead_posture = self.trailhead_posture.disarm();
                self.trailhead_drag = None;
                self.dissolve_focus();
            }
            self.water.click(select.rect);
        }
    }

    fn area_rows(
        &mut self,
        ui: &mut egui::Ui,
        mutable: bool,
        renameable: bool,
    ) -> Option<(String, egui::Rect)> {
        let areas = self
            .regions
            .iter()
            .enumerate()
            .map(|(slot, region)| (slot, region.id.clone()))
            .collect::<Vec<_>>();
        let mut excision = None;
        let mut rename_action = None;
        for (slot, id) in areas {
            if let Some(draft) = self.area_rename.as_mut().filter(|draft| draft.region == id) {
                let _row = ui.horizontal(|ui| {
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut draft.text)
                            .font(egui::TextStyle::Monospace)
                            .char_limit(80)
                            .desired_width(116.0),
                    );
                    crate::witness::anchor(ui, Target::AreaRenameField(slot), edit.rect);
                    if draft.seize_focus {
                        edit.request_focus();
                        draft.seize_focus = false;
                    }
                    let save = chrome::command(ui, "SAVE", true)
                        .on_hover_text("Commit this map-area name · Enter");
                    let cancel = chrome::command(ui, "CANCEL", false)
                        .on_hover_text("Cancel this rename · Esc");
                    let (enter, escape) = rename_shortcuts(ui, &edit);
                    if enter || save.clicked() {
                        rename_action = Some(AreaRenameAction::Commit);
                    } else if escape || cancel.clicked() {
                        rename_action = Some(AreaRenameAction::Cancel);
                    }
                });
                continue;
            }
            let action = area_row(
                ui,
                &mut self.water,
                self.region_names.get(&id).map(String::as_str),
                slot,
                mutable,
                renameable,
            );
            match action {
                Some(AreaRowAction::Remove(rect)) => excision = Some((id, rect)),
                Some(AreaRowAction::Rename) => {
                    rename_action = Some(AreaRenameAction::Begin(id));
                }
                None => {}
            }
        }
        match rename_action {
            Some(AreaRenameAction::Begin(region)) => {
                let text = self.region_names.get(&region).cloned().unwrap_or_default();
                self.area_rename = Some(AreaRenameDraft {
                    region,
                    text,
                    seize_focus: true,
                });
            }
            Some(AreaRenameAction::Commit) => self.commit_area_rename(),
            Some(AreaRenameAction::Cancel) => self.area_rename = None,
            None => {}
        }
        excision
    }

    fn area_refresher(&mut self, ui: &mut egui::Ui, mutable: bool) {
        if !self.regions.is_empty() {
            let refresh = ui.add_enabled(
                !self.offline && mutable,
                chrome::command_button("REFRESH TRAILS", false)
                    .min_size(vec2(ui.available_width(), 24.0)),
            );
            crate::witness::anchor(ui, Target::RefreshTrails, refresh.rect);
            chrome::tension(ui, &refresh);
            if refresh.clicked() {
                match self.strike_corpus(ui.ctx(), TrailDataMutation::Refresh) {
                    Ok(()) => self.water.click(refresh.rect),
                    Err(err) => self.status = format!("Could not refresh trails: {err:#}"),
                }
            }
        }
    }

    fn commit_area_rename(&mut self) {
        let Some(draft) = self.area_rename.take() else {
            return;
        };
        match trailgen_data::name_region(&self.root, &draft.region, &draft.text) {
            Ok(config) => {
                self.region_names = config.region_names;
                "Map area named.".clone_into(&mut self.status);
            }
            Err(err) => self.status = format!("Could not name that map area: {err:#}"),
        }
    }

    fn trail_details_panel(&mut self, ui: &mut egui::Ui) {
        let summary = self.trail_summary();
        let name = summary.as_ref().map(|(name, _)| name.as_str());
        let saved_id = match self.view.focus() {
            Some(Focus::Saved(id)) => Some(id.clone()),
            Some(Focus::Candidate { .. }) | None => None,
        };
        let mut action = None;
        let mut rename_action = None;
        let mut editor_name_action = None;

        let _identity = ui.horizontal(|ui| {
            if self.view.is_editing() {
                editor_name_action = self.editor_name_control(ui);
            } else if matches!(self.view.focus(), Some(Focus::Candidate { .. })) {
                action = self.candidate_name_control(ui, name.unwrap_or("UNNAMED TRAIL"));
            } else if let Some(name) = name {
                rename_action = self.focus_name_control(ui, saved_id.as_ref(), name);
            } else {
                let rename = ui
                    .add_enabled_ui(false, |ui| {
                        chrome::Monoglyph::symbol(chrome::Symbol::Rename)
                            .size(chrome::MechanismSize::Medium)
                            .show(ui)
                    })
                    .inner
                    .on_hover_text("Select or create a trail before renaming it");
                self.water.monoglyph(&rename);
                let _name = detail_title(ui, "NO ACTIVE TRAIL");
            }
        });
        ui.add_space(5.0);
        let object_action = self.trail_object_controls(ui);
        if action.is_none() {
            action = object_action;
        }
        if let Some(confirmation) = self.trail_delete_confirmation(ui) {
            action = Some(confirmation);
        }
        if self.view.is_editing()
            && let Some(transaction) = self.editor_transaction_controls(ui)
        {
            action = Some(transaction);
        }

        ui.add_space(5.0);
        let metrics = summary
            .as_ref()
            .and_then(|(_, metrics)| metrics.as_ref())
            .map_or_else(readout::empty_metrics_summary, |metrics| {
                readout::metrics_summary(metrics, self.base_pace)
            });
        let _metrics = detail_text(ui, metrics, chrome::MUTED);
        if let Some(standing) = self
            .trail_standing()
            .filter(|standing| *standing != TrailStanding::Established)
        {
            let _standing = ui.colored_label(
                detail_standing_color(standing),
                chrome::TypeRole::Annotation
                    .text(format!(
                        "PATH STATUS · {}",
                        map::trail_standing_label(standing)
                    ))
                    .family(egui::FontFamily::Monospace),
            );
        }
        if self.view.is_editing() {
            ui.add_space(6.0);
            self.editor_context(ui);
        }

        let reconcile = rename_action.is_some() || editor_name_action.is_some() || action.is_some();
        self.enact_rename_action(rename_action);
        self.enact_editor_name(editor_name_action.as_ref());
        self.enact_trail_action(action.as_ref());
        if reconcile {
            ui.ctx()
                .request_discard("Trail Details changed its structural state");
        }
    }

    fn result_ordering(&mut self, ui: &mut egui::Ui) {
        if self.candidates.is_none() {
            return;
        }
        let mut sort = None;
        let mut clear = None;
        ui.add_space(9.0);
        let _label = ui.label(chrome::eyebrow("ORDER RESULTS"));
        let _row = ui.horizontal_wrapped(|ui| {
            for candidate in TrailSort::ALL {
                let response = chrome::command(ui, candidate.label(), self.sort == candidate);
                if response.clicked() && self.sort != candidate {
                    sort = Some((candidate, response.rect));
                }
            }
            if self
                .candidates
                .as_ref()
                .is_some_and(|run| !run.routes.is_empty())
            {
                let response = chrome::command(ui, "CLEAR", false)
                    .on_hover_text("Clear generated candidates without changing Saved Trails");
                if response.clicked() {
                    clear = Some(response.rect);
                }
            }
        });
        if let Some((sort, rect)) = sort {
            self.sort = sort;
            self.water.select(rect);
        }
        if let Some(rect) = clear {
            if self.forge_phase.active() {
                self.stop_search();
            }
            self.candidates = None;
            self.results_open = false;
            self.edicts.clear();
            self.edict_history.clear();
            self.search_due = None;
            "Search results cleared. Saved trails are untouched.".clone_into(&mut self.status);
            self.water.click(rect);
        }
    }

    fn candidate_name_control(&mut self, ui: &mut egui::Ui, name: &str) -> Option<TrailAction> {
        let editable =
            self.sinew.is_some() && self.corpus.is_none() && self.focus_design().is_some();
        let rename = ui
            .add_enabled_ui(editable, |ui| {
                chrome::Monoglyph::symbol(chrome::Symbol::Rename)
                    .size(chrome::MechanismSize::Medium)
                    .show(ui)
            })
            .inner
            .on_hover_text(if editable {
                "Edit this candidate's title"
            } else {
                "This candidate is not currently editable"
            });
        self.water.monoglyph(&rename);
        crate::witness::anchor(ui, Target::FocusRename, rename.rect);
        let _name = detail_title(ui, name.to_ascii_uppercase());
        rename.clicked().then_some(TrailAction::EditAndRename)
    }

    fn trail_object_controls(&mut self, ui: &mut egui::Ui) -> Option<TrailAction> {
        let editing = self.view.is_editing();
        let candidate = matches!(self.view.focus(), Some(Focus::Candidate { .. }));
        let saved = matches!(self.view.focus(), Some(Focus::Saved(_)));
        let new_enabled = !editing
            && !candidate
            && self.sinew.is_some()
            && !self.forge_phase.active()
            && self.corpus.is_none();
        let editable = !editing
            && self.sinew.is_some()
            && self.corpus.is_none()
            && self.focus_design().is_some();
        let mut action = None;
        let _row = ui.horizontal(|ui| {
            let new_trail = ui
                .add_enabled_ui(new_enabled, |ui| {
                    chrome::Monoglyph::symbol(chrome::Symbol::Add)
                        .size(chrome::MechanismSize::Medium)
                        .show(ui)
                })
                .inner
                .on_hover_text(if editing || candidate {
                    "Discard or save the existing trail to make a new one"
                } else if new_enabled {
                    "Create a new empty trail"
                } else {
                    "Wait for the trail network to become ready"
                });
            crate::witness::anchor(ui, Target::NewTrail, new_trail.rect);
            self.water.monoglyph(&new_trail);
            if new_trail.clicked() {
                action = Some(TrailAction::New);
            }

            let delete_enabled = !editing && (candidate || saved);
            let delete = ui
                .add_enabled_ui(delete_enabled, |ui| {
                    chrome::Monoglyph::symbol(chrome::Symbol::Delete)
                        .size(chrome::MechanismSize::Medium)
                        .show(ui)
                })
                .inner
                .on_hover_text(if editing {
                    "Save or discard the active edit before deleting this trail"
                } else if candidate {
                    "Discard this unsaved candidate"
                } else if saved {
                    "Delete this saved trail"
                } else {
                    "Select a trail before deleting it"
                });
            crate::witness::anchor(ui, Target::FocusDelete, delete.rect);
            self.water.monoglyph(&delete);
            if delete.clicked() {
                action = Some(if candidate {
                    TrailAction::DismissCandidate
                } else {
                    TrailAction::RequestDelete
                });
            }

            if candidate {
                let save = ui
                    .add_enabled_ui(self.sinew.is_some() && self.corpus.is_none(), |ui| {
                        chrome::Monoglyph::symbol(chrome::Symbol::Save)
                            .size(chrome::MechanismSize::Medium)
                            .show(ui)
                    })
                    .inner
                    .on_hover_text("Save this candidate to the project");
                crate::witness::anchor(ui, Target::FocusSave, save.rect);
                self.water.monoglyph(&save);
                if save.clicked() {
                    action = Some(TrailAction::SaveCandidate);
                }
            }

            if !editing {
                let edit = ui
                    .add_enabled_ui(editable, |ui| {
                        commands::canon().button(Edict::EditTrail, ui)
                    })
                    .inner;
                let edit_clicked = edit.clicked();
                let edit = edit.into_response().on_disabled_hover_text(
                    "Select an editable trail and wait for the trail network to become ready",
                );
                chrome::tension(ui, &edit);
                crate::witness::anchor(ui, Target::FocusEdit, edit.rect);
                if edit_clicked {
                    action = Some(TrailAction::Edit(edit.rect));
                }
            }
        });
        action
    }

    fn trail_delete_confirmation(&mut self, ui: &mut egui::Ui) -> Option<TrailAction> {
        let Some(Focus::Saved(id)) = self.view.focus() else {
            return None;
        };
        if self.delete_confirmation.as_ref() != Some(id) {
            return None;
        }
        let mut action = None;
        ui.add_space(4.0);
        let _row = ui.horizontal(|ui| {
            let _warning = ui.colored_label(chrome::HOT, chrome::eyebrow("DELETE TRAIL?"));
            let confirm = chrome::Monoglyph::symbol(chrome::Symbol::Delete)
                .size(chrome::MechanismSize::Medium)
                .show(ui)
                .on_hover_text("Permanently delete this saved trail");
            let cancel = chrome::Monoglyph::symbol(chrome::Symbol::Remove)
                .size(chrome::MechanismSize::Medium)
                .show(ui)
                .on_hover_text("Keep this saved trail");
            crate::witness::anchor(ui, Target::FocusDeleteConfirm, confirm.rect);
            crate::witness::anchor(ui, Target::FocusDeleteCancel, cancel.rect);
            self.water.monoglyph(&confirm);
            self.water.monoglyph(&cancel);
            if confirm.clicked() {
                action = Some(TrailAction::ConfirmDelete);
            } else if cancel.clicked() {
                action = Some(TrailAction::CancelDelete);
            }
        });
        action
    }

    fn editor_transaction_controls(&mut self, ui: &mut egui::Ui) -> Option<TrailAction> {
        let editor = self.view.editor()?;
        let ready = editor.ready();
        let can_undo = editor.can_undo();
        let can_redo = editor.can_redo();
        let shortcut = |edict| {
            commands::canon()
                .shortcuts(edict)
                .iter()
                .map(|shortcut| shortcut.label(ui.ctx()))
                .collect::<Vec<_>>()
                .join(" / ")
        };
        let discard_shortcut = shortcut(Edict::DiscardTrailEdit);
        let save_shortcut = shortcut(Edict::SaveTrail);
        let undo_shortcut = shortcut(Edict::UndoTrailEdit);
        let redo_shortcut = shortcut(Edict::RedoTrailEdit);
        let mut action = None;
        ui.add_space(4.0);
        let _row = ui.horizontal(|ui| {
            let discard = chrome::Monoglyph::symbol(chrome::Symbol::Remove)
                .finish(chrome::MonoglyphFinish::Danger)
                .size(chrome::MechanismSize::Medium)
                .show(ui)
                .on_hover_text(format!(
                    "Discard changes and exit the editor · {discard_shortcut}"
                ));
            let save = ui
                .add_enabled_ui(ready, |ui| {
                    chrome::Monoglyph::symbol(chrome::Symbol::Save)
                        .size(chrome::MechanismSize::Medium)
                        .show(ui)
                })
                .inner
                .on_hover_text(format!("Save this trail to the project · {save_shortcut}"));
            let undo = ui
                .add_enabled_ui(can_undo, |ui| {
                    chrome::Monoglyph::symbol(chrome::Symbol::Undo)
                        .size(chrome::MechanismSize::Medium)
                        .show(ui)
                })
                .inner
                .on_hover_text(format!("Undo trail edit · {undo_shortcut}"));
            let redo = ui
                .add_enabled_ui(can_redo, |ui| {
                    chrome::Monoglyph::symbol(chrome::Symbol::Redo)
                        .size(chrome::MechanismSize::Medium)
                        .show(ui)
                })
                .inner
                .on_hover_text(format!("Redo trail edit · {redo_shortcut}"));
            crate::witness::anchor(ui, Target::EditorDiscard, discard.rect);
            crate::witness::anchor(ui, Target::EditorSave, save.rect);
            crate::witness::anchor(ui, Target::EditorUndo, undo.rect);
            crate::witness::anchor(ui, Target::EditorRedo, redo.rect);
            self.water.monoglyph(&discard);
            self.water.monoglyph(&save);
            self.water.monoglyph(&undo);
            self.water.monoglyph(&redo);
            action = if discard.clicked() {
                Some(TrailAction::DiscardEdit)
            } else if save.clicked() {
                Some(TrailAction::SaveEdit)
            } else if undo.clicked() {
                Some(TrailAction::UndoEdit)
            } else if redo.clicked() {
                Some(TrailAction::RedoEdit)
            } else {
                None
            };
        });
        action
    }

    fn focus_name_control(
        &mut self,
        ui: &mut egui::Ui,
        saved_id: Option<&TrailId>,
        name: &str,
    ) -> Option<RenameAction> {
        let Some(draft) = self
            .rename
            .as_mut()
            .filter(|draft| Some(&draft.trail) == saved_id)
        else {
            let action = saved_id.and_then(|id| {
                let rename = chrome::Monoglyph::symbol(chrome::Symbol::Rename)
                    .size(chrome::MechanismSize::Medium)
                    .show(ui)
                    .on_hover_text(format!(
                        "Rename this saved trail · {}",
                        commands::canon().shortcuts(Edict::RenameFocused)[0].label(ui.ctx())
                    ));
                self.water.monoglyph(&rename);
                crate::witness::anchor(ui, Target::FocusRename, rename.rect);
                rename
                    .clicked()
                    .then(|| RenameAction::Begin(id.clone(), rename.rect))
            });
            let _name = detail_title(ui, name.to_ascii_uppercase());
            return action;
        };
        let edit = ui.add_sized(
            [190.0, 24.0],
            egui::TextEdit::singleline(&mut draft.text)
                .font(egui::TextStyle::Monospace)
                .text_color(chrome::TEXT)
                .char_limit(80),
        );
        crate::witness::anchor(ui, Target::RenameField, edit.rect);
        if draft.seize_focus {
            edit.request_focus();
            draft.seize_focus = false;
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        let valid = trail_name_is_valid(&draft.text);
        let (enter, escape) = rename_shortcuts(ui, &edit);
        let save = chrome::command_enabled(ui, valid, "SAVE", true)
            .on_hover_text("Commit this trail name · Enter");
        let cancel = chrome::command(ui, "CANCEL", false).on_hover_text("Cancel this rename · Esc");
        if valid && (enter || save.clicked()) {
            Some(RenameAction::Commit)
        } else if escape || cancel.clicked() {
            Some(RenameAction::Cancel)
        } else {
            None
        }
    }

    fn enact_rename_action(&mut self, action: Option<RenameAction>) {
        match action {
            Some(RenameAction::Begin(id, rect)) => {
                self.begin_rename(id);
                self.water.click(rect);
            }
            Some(RenameAction::Commit) => self.commit_rename(),
            Some(RenameAction::Cancel) => self.rename = None,
            None => {}
        }
    }

    fn editor_name_control(&mut self, ui: &mut egui::Ui) -> Option<EditorNameAction> {
        let editor = self.view.editor_mut()?;
        let Some(draft) = editor.name_draft.as_mut() else {
            let name = editor.name.to_ascii_uppercase();
            let rename = chrome::Monoglyph::symbol(chrome::Symbol::Rename)
                .size(chrome::MechanismSize::Medium)
                .show(ui)
                .on_hover_text(format!(
                    "Rename this trail · {}",
                    commands::canon().shortcuts(Edict::RenameEditor)[0].label(ui.ctx())
                ));
            self.water.monoglyph(&rename);
            crate::witness::anchor(ui, Target::EditorRename, rename.rect);
            let _name = detail_title(ui, name);
            return rename
                .clicked()
                .then_some(EditorNameAction::Begin(rename.rect));
        };
        let edit = ui.add_sized(
            [150.0, 24.0],
            egui::TextEdit::singleline(&mut draft.text)
                .font(egui::TextStyle::Monospace)
                .text_color(chrome::TEXT)
                .char_limit(80),
        );
        crate::witness::anchor(ui, Target::EditorRenameField, edit.rect);
        if draft.seize_focus {
            edit.request_focus();
            draft.seize_focus = false;
        }
        let valid = trail_name_is_valid(&draft.text);
        let (enter, escape) = rename_shortcuts(ui, &edit);
        let save = chrome::command_enabled(ui, valid, "SAVE", true)
            .on_hover_text("Commit this trail name · Enter");
        let cancel = chrome::command(ui, "CANCEL", false).on_hover_text("Cancel · Esc");
        if valid && (enter || save.clicked()) {
            Some(EditorNameAction::Commit)
        } else if escape || cancel.clicked() {
            Some(EditorNameAction::Cancel)
        } else {
            None
        }
    }

    fn enact_trail_action(&mut self, action: Option<&TrailAction>) {
        match action {
            Some(TrailAction::New) => {
                self.begin_editor(EditorOrigin::New, None);
            }
            Some(TrailAction::DismissCandidate) => {
                self.leave_focus();
                "Unsaved candidate discarded.".clone_into(&mut self.status);
            }
            Some(TrailAction::SaveCandidate) => {
                self.save_focused_candidate();
            }
            Some(TrailAction::Edit(rect)) => {
                self.edit_focus();
                self.water.click(*rect);
            }
            Some(TrailAction::EditAndRename) => {
                self.edit_focus();
                self.begin_editor_rename();
            }
            Some(TrailAction::RequestDelete) => {
                self.delete_confirmation = match self.view.focus() {
                    Some(Focus::Saved(id)) => Some(id.clone()),
                    Some(Focus::Candidate { .. }) | None => None,
                };
            }
            Some(TrailAction::ConfirmDelete) => {
                self.delete_focused_trail();
            }
            Some(TrailAction::CancelDelete) => {
                self.delete_confirmation = None;
            }
            Some(TrailAction::DiscardEdit) => self.discard_editor(),
            Some(TrailAction::SaveEdit) => self.save_editor(),
            Some(TrailAction::UndoEdit) => self.undo_editor(),
            Some(TrailAction::RedoEdit) => self.redo_editor(),
            None => {}
        }
    }
}

fn detail_text(
    ui: &mut egui::Ui,
    text: impl Into<ExplainedText>,
    color: Color32,
) -> egui::Response {
    let text = text.into();
    let response = ui.label(
        chrome::TypeRole::Label
            .text(text.text())
            .family(egui::FontFamily::Monospace)
            .color(color),
    );
    text.explain(response)
}

fn detail_title(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    ui.label(
        chrome::TypeRole::Heading
            .text(text)
            .family(egui::FontFamily::Monospace)
            .strong()
            .color(chrome::TEXT),
    )
}

const fn detail_standing_color(standing: TrailStanding) -> Color32 {
    match standing {
        TrailStanding::Unknown => chrome::MUTED,
        known => map::trail_standing_color(known),
    }
}

fn rename_shortcuts(ui: &egui::Ui, edit: &egui::Response) -> (bool, bool) {
    // Response focus queries lock egui's context; keep them outside input closures.
    let focused = edit.has_focus();
    let relinquished = edit.lost_focus();
    ui.input(|input| {
        (
            (focused || relinquished) && input.key_pressed(egui::Key::Enter),
            focused && input.key_pressed(egui::Key::Escape),
        )
    })
}

fn search_progress(ui: &mut egui::Ui, progress: SearchProgress) {
    let fraction = match progress.stage {
        SearchStage::Preparing | SearchStage::Exploring => {
            progress.explored as f32 / progress.limit.max(1) as f32
        }
        SearchStage::Ranking => 1.0,
    };
    let _label = ui.label(
        chrome::TypeRole::Annotation
            .text(search_progress_text(progress).to_ascii_uppercase())
            .family(egui::FontFamily::Monospace)
            .color(chrome::HOT),
    );
    let _progress = ui.add(
        egui::ProgressBar::new(fraction)
            .desired_width(ui.available_width())
            .desired_height(7.0)
            .fill(chrome::HOT)
            .animate(progress.stage != SearchStage::Ranking),
    );
}

fn distance_range(ui: &mut egui::Ui, floor_m: &mut f64, ceiling_m: &mut f64) -> SearchEdit {
    let mut low = *floor_m / 1_000.0;
    let mut high = *ceiling_m / 1_000.0;
    let edit = measure_range(
        ui,
        MeasureKind::Distance,
        &mut low,
        &mut high,
        0.1,
        [None, Some(Target::DistanceMax)],
    );
    if edit.changed {
        *floor_m = low * 1_000.0;
        *ceiling_m = high * 1_000.0;
    }
    edit
}

fn moving_time_range(ui: &mut egui::Ui, floor_s: &mut f64, ceiling_s: &mut f64) -> SearchEdit {
    let mut low = *floor_s / 3_600.0;
    let mut high = *ceiling_s / 3_600.0;
    let edit = measure_range(
        ui,
        MeasureKind::MovingTime,
        &mut low,
        &mut high,
        0.25,
        [Some(Target::MovingTimeMin), Some(Target::MovingTimeMax)],
    );
    if edit.changed {
        *floor_s = low * 3_600.0;
        *ceiling_s = high * 3_600.0;
    }
    edit
}

fn measure_range(
    ui: &mut egui::Ui,
    kind: MeasureKind,
    minimum: &mut f64,
    maximum: &mut f64,
    speed: f64,
    targets: [Option<Target>; 2],
) -> SearchEdit {
    ui.vertical(|ui| {
        let label = ui.label(chrome::eyebrow(kind.label()));
        let _label = kind.glosses().explain(label);
        ui.horizontal(|ui| {
            let low = ui.add(
                egui::DragValue::new(minimum)
                    .prefix("MIN ")
                    .range(0.0..=1_000_000.0)
                    .speed(speed)
                    .max_decimals(1),
            );
            if let Some(target) = targets[0] {
                crate::witness::anchor(ui, target, low.rect);
            }
            let high = ui.add(
                egui::DragValue::new(maximum)
                    .prefix("MAX ")
                    .range(0.0..=1_000_000.0)
                    .speed(speed)
                    .max_decimals(1),
            );
            if let Some(target) = targets[1] {
                crate::witness::anchor(ui, target, high.rect);
            }
            let low_changed = low.changed();
            let high_changed = high.changed();
            let low_submitted = response_submitted(ui, &low);
            let high_submitted = response_submitted(ui, &high);
            reconcile_range(minimum, maximum, low_changed, high_changed);
            let _low = kind.glosses().explain(low);
            let _high = kind.glosses().explain(high);
            SearchEdit {
                changed: low_changed || high_changed,
                submitted: low_submitted || high_submitted,
            }
        })
        .inner
    })
    .inner
}

fn response_submitted(ui: &egui::Ui, response: &egui::Response) -> bool {
    let owns_submission = response.has_focus() || response.lost_focus();
    owns_submission && ui.input(|input| input.key_pressed(egui::Key::Enter))
}

fn reconcile_range(minimum: &mut f64, maximum: &mut f64, low_changed: bool, high_changed: bool) {
    if low_changed && *minimum > *maximum {
        *minimum = *maximum;
    }
    if high_changed && *maximum < *minimum {
        *maximum = *minimum;
    }
}

struct LibraryResponses {
    open: egui::Response,
    visibility: chrome::MonoglyphResponse,
    export: chrome::MonoglyphResponse,
}

fn library_button(
    ui: &mut egui::Ui,
    trail: &SavedTrail,
    selected: bool,
    enabled: bool,
    latched: &mut bool,
) -> LibraryResponses {
    ui.horizontal(|ui| {
        let mechanism = chrome::MechanismSize::Medium;
        let mechanism_side = mechanism.side();
        let mechanism_span = ui.spacing().item_spacing.x + mechanism_side;
        let open_width = 2.0_f32
            .mul_add(-mechanism_span, ui.available_width())
            .max(1.0);
        let open = ui
            .add_enabled_ui(enabled, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(open_width, 38.0), egui::Sense::hover());
                ui.interact(
                    rect,
                    ui.id().with(("saved-trail", trail.id.as_str())),
                    egui::Sense::click(),
                )
            })
            .inner;
        let rect = open.rect;
        if ui.is_rect_visible(rect) {
            let fill = if selected {
                chrome::RAISED
            } else if open.hovered() {
                chrome::SURFACE.gamma_multiply(1.12)
            } else {
                chrome::SURFACE
            };
            let stroke = Stroke::new(
                if selected { 1.4_f32 } else { 1.0_f32 },
                if selected {
                    chrome::HOT
                } else {
                    chrome::EDGE_STRONG
                },
            );
            let _plate = ui
                .painter()
                .rect(rect, 1.0, fill, stroke, egui::StrokeKind::Inside);
            let ink = if enabled {
                if selected { chrome::HOT } else { chrome::TEXT }
            } else {
                chrome::MUTED
            };
            ui.painter().text(
                rect.left_top() + vec2(8.0, 5.0),
                egui::Align2::LEFT_TOP,
                trail.name.to_ascii_uppercase(),
                chrome::spatial_font(ui.ctx(), 12.5, egui::FontFamily::Monospace),
                ink,
            );
            ui.painter().text(
                rect.left_bottom() + vec2(8.0, -5.0),
                egui::Align2::LEFT_BOTTOM,
                readout::library_measurements(&trail.metrics),
                chrome::spatial_font(ui.ctx(), 10.5, egui::FontFamily::Monospace),
                chrome::MUTED,
            );
            let load = readout::library_load(&trail.metrics);
            ui.painter().text(
                rect.right_bottom() + vec2(-8.0, -5.0),
                egui::Align2::RIGHT_BOTTOM,
                load.text(),
                chrome::spatial_font(ui.ctx(), 10.5, egui::FontFamily::Monospace),
                chrome::MUTED,
            );
        }
        let visibility = chrome::Monoglyph::symbol(chrome::Symbol::Visibility)
            .size(mechanism)
            .show_latched(ui, latched)
            .on_hover_text(if *latched {
                "Hide from map"
            } else {
                "Show on map"
            });
        let export = ui
            .add_enabled_ui(enabled, |ui| {
                chrome::Monoglyph::symbol(chrome::Symbol::Export)
                    .size(mechanism)
                    .show(ui)
            })
            .inner
            .on_hover_text("Export GPX");
        LibraryResponses {
            open,
            visibility,
            export,
        }
    })
    .inner
}

fn area_row(
    ui: &mut egui::Ui,
    water: &mut Surface,
    name: Option<&str>,
    slot: usize,
    mutable: bool,
    renameable: bool,
) -> Option<AreaRowAction> {
    let mut action = None;
    let name = name.map_or_else(|| format!("AREA {slot:02}"), str::to_ascii_uppercase);
    let _row = ui.horizontal(|ui| {
        let remove = ui
            .add_enabled_ui(mutable, |ui| {
                chrome::Monoglyph::symbol(chrome::Symbol::Delete)
                    .size(chrome::MechanismSize::Medium)
                    .show(ui)
            })
            .inner
            .on_hover_text("Remove this downloaded area and update trails.");
        water.monoglyph(&remove);
        let rename = ui
            .add_enabled_ui(renameable, |ui| {
                chrome::Monoglyph::symbol(chrome::Symbol::Rename)
                    .size(chrome::MechanismSize::Medium)
                    .show(ui)
            })
            .inner
            .on_hover_text("Rename this map area");
        water.monoglyph(&rename);
        crate::witness::anchor(ui, Target::AreaRename(slot), rename.rect);
        let _label = ui.add(egui::Label::new(chrome::muted(name)).truncate());
        if remove.clicked() {
            action = Some(AreaRowAction::Remove(remove.rect));
        } else if rename.clicked() {
            action = Some(AreaRowAction::Rename);
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_shortcuts_do_not_reenter_egui_input_lock() {
        let context = egui::Context::default();
        let mut name = "Harriman South Lows".to_owned();
        context
            .run_ui(egui::RawInput::default(), |ui| {
                let edit = ui.text_edit_singleline(&mut name);
                edit.request_focus();
                assert_eq!(rename_shortcuts(ui, &edit), (false, false));
            })
            .drop_without_applying_deltas();

        let mut enter = egui::RawInput::default();
        enter.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        context
            .run_ui(enter, |ui| {
                let edit = ui.text_edit_singleline(&mut name);
                assert_eq!(rename_shortcuts(ui, &edit), (true, false));
            })
            .drop_without_applying_deltas();
    }
}
