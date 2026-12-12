use super::{
    EditorFault, EditorNameAction, EditorNameDraft, EditorOrigin, EditorReturn, Fit, Focus,
    InspectorPanel, PendingClosure, TRAILHEAD_SNAP_M, TrailApp, TrailEditor, TrailSketch, UndoLog,
    WorkbenchView, coordinate_text, trail_name_is_valid,
};
use crate::{portfolio, profile::ElevationProfile};
use anyhow::{Context as _, Result};
use crossbeam_channel::{Receiver, bounded};
use eternalist_apps::{
    NativeWake,
    responsiveness::{Drain, SupersedingSender, superseding_channel},
};
use eternalist_cartography::Frame;
use std::{sync::Arc, thread};
use trailgen_core::{
    Coord, EdgeIndex, LoopConstraints, RouteShape, RoutingLaw, SupportPoint, Trail,
    TrailRealization, TrailgenError, WalkGraph, WalkRouter,
};

impl TrailEditor {
    pub(super) fn forge(
        name: String,
        origin: EditorOrigin,
        return_to: EditorReturn,
        shape: RouteShape,
        support_points: Vec<SupportPoint>,
    ) -> Self {
        Self {
            name,
            name_draft: None,
            origin,
            return_to,
            shape,
            coordinate_callouts: vec![false; support_points.len()],
            support_points,
            realization: None,
            realizing: None,
            closing: None,
            profile: None,
            fault: None,
            notice: None,
            history: UndoLog::default(),
            drag: None,
        }
    }

    pub(super) const fn current(&self) -> Option<&TrailRealization> {
        if self.drag.is_none() && self.realizing.is_none() && self.fault.is_none() {
            self.realization.as_ref()
        } else {
            None
        }
    }

    pub(super) const fn ready(&self) -> bool {
        self.current().is_some()
    }

    pub(super) fn sketch(&self) -> TrailSketch {
        TrailSketch {
            shape: self.shape,
            support_points: self.support_points.clone(),
        }
    }

    pub(super) fn durable_sketch(&self) -> TrailSketch {
        if let Some(closure) = &self.closing {
            return closure.before.clone();
        }
        self.drag
            .as_ref()
            .map_or_else(|| self.sketch(), |drag| drag.before.clone())
    }

    fn begin_closure(&mut self) {
        let retry = self.finish_drag() || self.realizing.is_some();
        self.closing = Some(PendingClosure {
            before: self.sketch(),
            fault: self.fault.take(),
            retry,
        });
        self.shape = RouteShape::Loop;
    }

    // A subsequent gesture on the loop accepts that topology too.
    fn accept_closure(&mut self) {
        if let Some(closure) = self.closing.take() {
            self.history.commit(closure.before);
        }
    }

    fn reject_closure(&mut self, closure: PendingClosure) -> bool {
        self.shape = closure.before.shape;
        if let Some(drag) = &mut self.drag {
            drag.before.shape = self.shape;
        }
        self.realizing = None;
        self.fault = closure.fault;
        closure.retry
    }

    pub(super) fn can_undo(&self) -> bool {
        self.closing.is_some() || self.history.can_undo()
    }

    pub(super) fn can_redo(&self) -> bool {
        self.closing.is_none() && self.history.can_redo()
    }

    pub(super) fn checkpoint(&mut self) {
        self.finish_drag();
        self.accept_closure();
        self.history.commit(self.sketch());
    }

    fn excise_support(&mut self, slot: usize) -> bool {
        if slot >= self.support_points.len() {
            return false;
        }
        self.checkpoint();
        self.support_points.remove(slot);
        self.coordinate_callouts.remove(slot);
        true
    }

    fn finish_drag(&mut self) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        let changed = drag.before != self.sketch();
        if changed {
            self.accept_closure();
            self.history.commit(drag.before);
        }
        changed
    }

    fn undo(&mut self) -> bool {
        self.finish_drag();
        self.accept_closure();
        let current = self.sketch();
        let Some(target) = self.history.undo(current) else {
            return false;
        };
        self.restore(target);
        true
    }

    fn redo(&mut self) -> bool {
        if self.finish_drag() {
            return true;
        }
        if self.closing.is_some() {
            return false;
        }
        let current = self.sketch();
        let Some(target) = self.history.redo(current) else {
            return false;
        };
        self.restore(target);
        true
    }

    fn restore(&mut self, target: TrailSketch) {
        self.shape = target.shape;
        self.replace_supports(target.support_points);
    }

    fn replace_supports(&mut self, support_points: Vec<SupportPoint>) {
        let mut callouts = vec![false; support_points.len()];
        let mut claimed = vec![false; self.support_points.len()];
        let mut unmatched_old = Vec::new();
        let mut unmatched_new = Vec::new();

        for (new_slot, support) in support_points.iter().enumerate() {
            if let Some(old_slot) = self
                .support_points
                .iter()
                .enumerate()
                .position(|(slot, old)| !claimed[slot] && old == support)
            {
                claimed[old_slot] = true;
                callouts[new_slot] = self.coordinate_callouts[old_slot];
            } else {
                unmatched_new.push(new_slot);
            }
        }
        unmatched_old.extend(
            claimed
                .iter()
                .enumerate()
                .filter_map(|(slot, claimed)| (!claimed).then_some(slot)),
        );
        if unmatched_old.len() == unmatched_new.len() {
            for (old_slot, new_slot) in unmatched_old.into_iter().zip(unmatched_new) {
                callouts[new_slot] = self.coordinate_callouts[old_slot];
            }
        }

        self.support_points = support_points;
        self.coordinate_callouts = callouts;
    }

    fn absorb_realization(&mut self, result: trailgen_core::Result<TrailRealization>) {
        self.realizing = None;
        match result {
            Ok(mut realization) => {
                self.accept_closure();
                realization.route.name.clone_from(&self.name);
                self.profile = ElevationProfile::forge(realization.graph(), &realization.route);
                self.realization = Some(realization);
                self.fault = None;
                self.notice = None;
            }
            Err(err) => {
                self.fault = Some(editor_fault(&err, self.support_points.len()));
                self.notice = None;
            }
        }
    }
}

struct EditorJob {
    serial: u64,
    shape: RouteShape,
    support_points: Vec<SupportPoint>,
    routing: RoutingLaw,
    constraints: LoopConstraints,
}

struct EditorEvent {
    serial: u64,
    result: trailgen_core::Result<TrailRealization>,
}

pub(super) struct EditorForge {
    command: SupersedingSender<EditorJob>,
    events: Receiver<EditorEvent>,
    _thread: thread::JoinHandle<()>,
}

impl EditorForge {
    pub(super) fn spawn(
        ctx: &egui::Context,
        graph: Arc<WalkGraph>,
        index: Arc<EdgeIndex>,
    ) -> Result<Self> {
        let (command, jobs) = superseding_channel::<EditorJob>();
        let (events_tx, events) = bounded(1);
        let wake = NativeWake::from_context(ctx);
        let worker = thread::Builder::new()
            .name("trail-realizer".to_owned())
            .spawn(move || {
                let router = WalkRouter::forge(&graph);
                while let Ok(job) = jobs.recv() {
                    let result = Trail::forge(job.shape, job.support_points, job.routing).and_then(
                        |trail| {
                            trail.realize_indexed(
                                // A rename can race this job; the editor supplies the name on receipt.
                                "",
                                &graph,
                                &index,
                                &router,
                                &job.constraints,
                                TRAILHEAD_SNAP_M,
                            )
                        },
                    );
                    if events_tx
                        .send(EditorEvent {
                            serial: job.serial,
                            result,
                        })
                        .is_err()
                    {
                        break;
                    }
                    let _woken = wake.request_foreground_repaint();
                }
            })
            .context("spawn trail realizer")?;
        Ok(Self {
            command,
            events,
            _thread: worker,
        })
    }

    fn strike(&self, job: EditorJob) -> bool {
        self.command.offer(job).is_ok()
    }
}

impl TrailApp {
    pub(super) fn begin_editor_rename(&mut self) {
        let Some(editor) = self.view.editor_mut() else {
            return;
        };
        if let Some(draft) = &mut editor.name_draft {
            draft.seize_focus = true;
        } else {
            editor.name_draft = Some(EditorNameDraft {
                text: editor.name.clone(),
                seize_focus: true,
            });
        }
    }

    pub(super) fn enact_editor_name(&mut self, action: Option<&EditorNameAction>) {
        match action {
            Some(EditorNameAction::Begin(rect)) => {
                self.begin_editor_rename();
                self.water.click(*rect);
            }
            Some(EditorNameAction::Commit) => {
                let Some(editor) = self.view.editor_mut() else {
                    return;
                };
                let Some(draft) = editor.name_draft.take() else {
                    return;
                };
                let name = draft.text.trim();
                name.clone_into(&mut editor.name);
                if let Some(realization) = &mut editor.realization {
                    name.clone_into(&mut realization.route.name);
                }
                "Trail renamed.".clone_into(&mut self.status);
            }
            Some(EditorNameAction::Cancel) => {
                if let Some(editor) = self.view.editor_mut() {
                    editor.name_draft = None;
                }
            }
            None => {}
        }
    }

    pub(super) fn place_editor_support(&mut self, requested: Coord) {
        let (Some(sinew), Some(editor)) = (&self.sinew, self.view.editor_mut()) else {
            return;
        };
        let Some(support) = sinew.snap_support(requested) else {
            editor.notice = Some("Move closer to a downloaded trail.".to_owned());
            return;
        };
        if editor.support_points.contains(&support) {
            return;
        }
        let slot = editor
            .current()
            .and_then(|realization| realization.support_insertion(requested))
            .filter(|insertion| {
                insertion.distance_m
                    <= Frame::new(self.viewport, self.map_rect).meters_per_point() * 11.0
            })
            .map_or(editor.support_points.len(), |insertion| insertion.slot);
        editor.checkpoint();
        editor.support_points.insert(slot, support);
        editor.coordinate_callouts.insert(slot, false);
        self.reforge_editor();
    }

    pub(super) fn preview_editor_support(&mut self, requested: Coord, slot: usize) {
        if let Some(support) = self
            .sinew
            .as_ref()
            .and_then(|sinew| sinew.snap_support(requested))
            && let Some(current) = self
                .view
                .editor_mut()
                .and_then(|editor| editor.support_points.get_mut(slot))
        {
            *current = support;
        }
    }

    pub(super) fn excise_editor_support(&mut self, slot: usize) {
        if !self
            .view
            .editor_mut()
            .is_some_and(|editor| editor.excise_support(slot))
        {
            return;
        }
        self.reforge_editor();
        self.status = format!("Pin {slot} deleted.");
    }

    pub(super) fn toggle_support_callout(&mut self, ctx: &egui::Context, slot: usize) {
        let Some(editor) = self.view.editor_mut() else {
            return;
        };
        let Some(visible) = editor.coordinate_callouts.get_mut(slot) else {
            return;
        };
        let coord = editor.support_points[slot].coord();
        *visible = !*visible;
        if *visible {
            let coordinates = coordinate_text(coord);
            ctx.copy_text(coordinates.clone());
            self.status = format!("Pin {slot} coordinates copied: {coordinates}");
        } else {
            self.status = format!("Pin {slot} coordinates hidden.");
        }
    }

    pub(super) fn finish_editor_drag(&mut self) {
        if self.view.editor_mut().is_some_and(TrailEditor::finish_drag) {
            self.reforge_editor();
        }
    }

    pub(super) fn undo_editor(&mut self) {
        if self.view.editor_mut().is_some_and(TrailEditor::undo) {
            self.reforge_editor();
        }
    }

    pub(super) fn redo_editor(&mut self) {
        if self.view.editor_mut().is_some_and(TrailEditor::redo) {
            self.reforge_editor();
        }
    }

    pub(super) fn reverse_editor(&mut self) {
        let (Some(sinew), Some(editor)) = (&self.sinew, self.view.editor_mut()) else {
            return;
        };
        let Some(realization) = editor.current() else {
            return;
        };
        let reversal = match realization.reverse_loop(&sinew.graph) {
            Ok(reversal) => reversal,
            Err(err) => {
                self.status = format!("Could not reverse this loop: {err:#}");
                editor.notice = Some(self.status.clone());
                return;
            }
        };
        editor.checkpoint();
        editor.shape = reversal.trail.shape;
        editor.replace_supports(reversal.trail.support_points);
        self.reforge_editor();
        self.status = match reversal.added_supports {
            0 => "Loop direction reversed.".to_owned(),
            1 => "Loop direction reversed; added 1 pin to preserve the exact route.".to_owned(),
            count => {
                format!("Loop direction reversed; added {count} pins to preserve the exact route.")
            }
        };
        if reversal.added_supports > 0
            && let Some(editor) = self.view.editor_mut()
        {
            editor.notice = Some(self.status.clone());
        }
    }

    pub(super) fn close_editor_loop(&mut self) {
        let Some(editor) = self.view.editor_mut() else {
            return;
        };
        if editor.support_points.len() < 2 {
            editor.notice = Some("Add another pin before closing the loop.".to_owned());
            return;
        }
        editor.begin_closure();
        "Closing loop…".clone_into(&mut self.status);
        self.reforge_editor();
    }

    pub(super) fn absorb_editor_events(&mut self, ctx: &egui::Context, drain: &mut Drain) {
        let Some(sinew) = &self.sinew else {
            return;
        };
        let events = &sinew.editor_forge.events;
        let mut latest = None;
        while let Some(event) = drain.receive(events) {
            latest = Some(event);
        }
        if !events.is_empty() {
            ctx.request_repaint();
        }
        let (Some(event), Some(editor)) = (latest, self.view.editor_mut()) else {
            return;
        };
        if editor.realizing != Some(event.serial) {
            return;
        }
        if let Err(error) = &event.result
            && let Some(closure) = editor.closing.take()
        {
            self.status = editor_fault(error, editor.support_points.len()).message;
            editor.notice = Some(self.status.clone());
            if editor.reject_closure(closure) {
                self.reforge_editor();
            }
            return;
        }
        if editor.closing.is_some() {
            "Loop closed.".clone_into(&mut self.status);
        }
        editor.absorb_realization(event.result);
    }

    pub(super) fn edit_focus(&mut self) {
        let Some(trail) = self.focus_design() else {
            "This trail has no canonical support-point design.".clone_into(&mut self.status);
            return;
        };
        let Some((name, _)) = self.focus_summary() else {
            return;
        };
        let origin = match self.view.focus() {
            Some(Focus::Candidate { .. }) => EditorOrigin::Candidate,
            Some(Focus::Saved(id)) => EditorOrigin::Saved(id.clone()),
            None => return,
        };
        self.begin_editor(origin, Some((name, trail)));
    }

    pub(super) fn begin_editor(&mut self, origin: EditorOrigin, seed: Option<(String, Trail)>) {
        let return_focus = match std::mem::replace(&mut self.view, WorkbenchView::Browse) {
            WorkbenchView::Browse => None,
            WorkbenchView::Focus(focus) => Some(focus),
            WorkbenchView::Edit(editor) => {
                self.view = WorkbenchView::Edit(editor);
                return;
            }
        };
        let (name, shape, support_points) = seed.map_or_else(
            || ("New Trail".to_owned(), RouteShape::Open, Vec::new()),
            |(name, trail)| (name, trail.shape, trail.support_points),
        );
        self.region_draft.disarm();
        self.boundary_draft.disarm();
        self.trailhead_posture = self.trailhead_posture.disarm();
        self.trailhead_drag = None;
        self.delete_confirmation = None;
        self.fit = Fit::None;
        self.view = WorkbenchView::Edit(Box::new(TrailEditor::forge(
            name,
            origin,
            EditorReturn {
                focus: return_focus,
                viewport: self.viewport,
            },
            shape,
            support_points,
        )));
        self.panel_activation = Some(InspectorPanel::TrailDetails);
        self.reforge_editor();
        "Trail editor ready. Place support points on the map.".clone_into(&mut self.status);
    }

    pub(super) fn reforge_editor(&mut self) {
        let Some(editor) = self.view.editor_mut() else {
            return;
        };
        editor.notice = None;
        if editor.support_points.len() < 2 {
            editor.realization = None;
            editor.realizing = None;
            editor.profile = None;
            editor.fault = None;
            return;
        }
        self.editor_serial = self.editor_serial.saturating_add(1);
        let job = EditorJob {
            serial: self.editor_serial,
            shape: editor.shape,
            support_points: editor.support_points.clone(),
            routing: self.params.routing,
            constraints: portfolio::manual_constraints(&self.defaults, editor.shape),
        };
        if self
            .sinew
            .as_ref()
            .is_some_and(|sinew| sinew.editor_forge.strike(job))
        {
            editor.realizing = Some(self.editor_serial);
            editor.fault = None;
            return;
        }
        "Trailgen could not update this route. Try again.".clone_into(&mut self.status);
        if let Some(closure) = editor.closing.take()
            && !editor.reject_closure(closure)
        {
            editor.notice = Some(self.status.clone());
            return;
        }
        editor.realizing = None;
        editor.fault = Some(EditorFault {
            message: self.status.clone(),
            support_slot: None,
        });
    }

    pub(super) fn save_editor(&mut self) {
        if let Some(draft) = self
            .view
            .editor()
            .and_then(|editor| editor.name_draft.as_ref())
        {
            if !trail_name_is_valid(&draft.text) {
                "Give this trail a name before saving.".clone_into(&mut self.status);
                return;
            }
            self.enact_editor_name(Some(&EditorNameAction::Commit));
        }
        let Some(editor) = self.view.editor() else {
            return;
        };
        let Some(realization) = editor.current() else {
            return;
        };
        let origin = editor.origin.clone();
        let had_focus = editor.return_to.focus.is_some();
        let return_viewport = editor.return_to.viewport;
        let result = match &origin {
            EditorOrigin::New | EditorOrigin::Candidate => {
                self.library.promote_realization(realization)
            }
            EditorOrigin::Saved(id) => self.library.replace_realization(id, realization),
        };
        match result {
            Ok(id) => {
                if !had_focus {
                    self.focus_frame.push(return_viewport);
                }
                self.view = WorkbenchView::Focus(Focus::Saved(id.clone()));
                self.panel_activation = Some(InspectorPanel::TrailDetails);
                self.delete_confirmation = None;
                if matches!(&origin, EditorOrigin::Saved(old) if old == &id) {
                    self.saved_projections.remove(&id);
                }
                self.fit = Fit::Saved(id);
                self.reconcile_saved_projections();
                self.inscribe_library();
                "Trail saved.".clone_into(&mut self.status);
            }
            Err(err) => self.status = format!("Could not save this trail: {err:#}"),
        }
    }

    pub(super) fn discard_editor(&mut self) {
        let editor = match std::mem::replace(&mut self.view, WorkbenchView::Browse) {
            WorkbenchView::Edit(editor) => editor,
            other => {
                self.view = other;
                return;
            }
        };
        self.viewport = editor.return_to.viewport;
        self.view = editor
            .return_to
            .focus
            .map_or(WorkbenchView::Browse, WorkbenchView::Focus);
        self.fit = Fit::None;
        "Trail edit discarded.".clone_into(&mut self.status);
    }
}

fn editor_fault(error: &TrailgenError, support_count: usize) -> EditorFault {
    let last = support_count.checked_sub(1);
    match error {
        TrailgenError::UnreachableSupport { from, to } => EditorFault {
            message: format!(
                "Pin {to} cannot reach pin {from} on the downloaded trails. Move pin {to} or add an intermediate pin."
            ),
            support_slot: Some(*to),
        },
        TrailgenError::SupportOffNetwork { slot, .. } => EditorFault {
            message: format!(
                "Pin {slot} is too far from a downloaded trail. Move it onto a trail."
            ),
            support_slot: Some(*slot),
        },
        TrailgenError::ShapeMismatch { actual, expected } => EditorFault {
            message: format!(
                "This design forms {actual:?}, not {expected:?}. Move a support point."
            ),
            support_slot: last,
        },
        TrailgenError::InvalidData(_) | TrailgenError::InvalidGeometry(_) => EditorFault {
            message: last.map_or_else(
                || "Trailgen could not connect these support points.".to_owned(),
                |slot| {
                    format!(
                        "Trailgen could not connect pin {slot} to the route. Move it or add an intermediate pin."
                    )
                },
            ),
            support_slot: last,
        },
        _ => EditorFault {
            message: error.to_string(),
            support_slot: last,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::PinDrag;
    use super::*;
    use eternalist_cartography::{Camera, World, Zoom};
    use trailgen_core::{SearchParams, SolverKind};

    #[test]
    fn editor_undo_restores_whole_gestures() {
        let first = SupportPoint::forge(Coord::new(-74.0, 41.0)).expect("valid support");
        let second = SupportPoint::forge(Coord::new(-73.99, 41.01)).expect("valid support");
        let mut editor = TrailEditor::forge(
            "test".to_owned(),
            EditorOrigin::New,
            EditorReturn {
                focus: None,
                viewport: Camera::WORLD,
            },
            RouteShape::OutAndBack,
            vec![first],
        );

        editor.checkpoint();
        editor.shape = RouteShape::Loop;
        assert!(editor.undo());
        assert_eq!(editor.shape, RouteShape::OutAndBack);
        assert!(editor.redo());
        assert_eq!(editor.shape, RouteShape::Loop);
        assert!(editor.undo());

        editor.checkpoint();
        editor.support_points.push(second);
        assert!(editor.undo());
        assert_eq!(editor.support_points, vec![first]);
        assert!(editor.redo());
        assert_eq!(editor.support_points, vec![first, second]);
        assert!(editor.undo());

        editor.drag = Some(PinDrag {
            slot: 0,
            before: editor.sketch(),
            grab: egui::Vec2::ZERO,
        });
        editor.support_points[0] = second;
        editor.finish_drag();
        assert!(editor.undo());
        assert_eq!(editor.support_points, vec![first]);
        assert!(editor.redo());
        assert_eq!(editor.support_points, vec![second]);
    }

    #[test]
    fn manual_autosave_rejects_uncommitted_drag_and_shape_previews() {
        let first = SupportPoint::forge(Coord::new(-74.0, 41.0)).expect("valid support");
        let dragged = SupportPoint::forge(Coord::new(-73.99, 41.01)).expect("valid support");
        let mut editor = TrailEditor::forge(
            "test".to_owned(),
            EditorOrigin::New,
            EditorReturn {
                focus: None,
                viewport: Camera::WORLD,
            },
            RouteShape::Open,
            vec![first, dragged],
        );

        editor.drag = Some(PinDrag {
            slot: 0,
            before: editor.sketch(),
            grab: egui::Vec2::ZERO,
        });
        editor.support_points[0] = dragged;
        assert_eq!(editor.durable_sketch().support_points, vec![first, dragged]);
        assert!(editor.finish_drag());
        assert!(editor.undo());
        editor.begin_closure();
        assert_eq!(editor.durable_sketch().shape, RouteShape::Open);
        let closure = editor.closing.take().expect("pending closure");
        assert!(!editor.reject_closure(closure));
        assert_eq!(editor.shape, RouteShape::Open);
        assert!(editor.redo(), "rejected closure preserves the redo branch");
    }

    #[test]
    fn invalid_editor_draft_retains_last_valid_route_and_profile() -> Result<()> {
        let graph = trailgen_core::GraphBuilder::default().build(
            &trailgen_core::io::geojson::network_from_str(include_str!(
                "../../../trailgen-core/tests/fixtures/mini_network.geojson"
            ))?,
        )?;
        let constraints = LoopConstraints {
            min_distance_m: 0.0,
            max_distance_m: 20_000.0,
            ..LoopConstraints::default()
        };
        let route = SolverKind::Exact
            .solve(
                SearchParams::default(),
                &graph,
                trailgen_core::VertexId(0),
                &constraints,
                1,
            )
            .into_iter()
            .next()
            .expect("fixture has a loop");
        let trail = Trail::infer(&graph, &route, RoutingLaw::default())
            .expect("fixture route has an exact design");
        let realization = trail.realize("candidate", &graph, &constraints, 1.0)?;

        let expected_edges = realization.route.edges.clone();
        let mut editor = TrailEditor::forge(
            "candidate".to_owned(),
            EditorOrigin::Candidate,
            EditorReturn {
                focus: Some(Focus::Candidate { identity: 0 }),
                viewport: Camera::new(
                    World::EQUATOR,
                    Zoom::new(14.0).expect("representable test zoom"),
                ),
            },
            trail.shape,
            trail.support_points,
        );
        "Renamed mid-flight".clone_into(&mut editor.name);
        editor.absorb_realization(Ok(realization));
        assert_eq!(
            editor.current().expect("current trail").route.name,
            editor.name
        );

        editor.absorb_realization(Err(TrailgenError::InvalidData(
            "transient unroutable draft".to_owned(),
        )));

        assert!(!editor.ready(), "an invalid draft cannot be saved");
        assert!(editor.profile.is_some(), "the last valid profile remains");
        assert_eq!(
            editor
                .realization
                .as_ref()
                .expect("last valid route remains")
                .route
                .edges,
            expected_edges
        );
        Ok(())
    }
}
