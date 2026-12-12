use super::{
    Fit, Focus, ForgePhase, PinDrag, TRAILHEAD_SNAP_M, TrailApp, TrailheadDrag, TrailheadPosture,
    WorkbenchView, coordinate_text, search_progress_text,
};
use crate::{
    chrome, civic_area, forge,
    library::{TrailId, Trailhead, TrailheadTarget},
    live_area::{self, RegionDraftEvent, ResizeEvent},
    map::{self, ENVELOPE, SELECTED_TRAIL_COLOR},
    search_boundary::{self, BoundaryEvent},
    trail_data::Mutation as TrailDataMutation,
};
use brass_poolrooms::water::Domain;
use egui::{Color32, Stroke, vec2};
use eternalist_cartography::{AnnotationComposition, Basemap, CartographicPlan, Frame, ScaleStyle};
use std::sync::Arc;
use trailgen_contract::Target;
use trailgen_core::{Coord, EdgeDisposition};
use trailgen_data::SurveyRegion;

#[derive(Clone, Copy, Default)]
struct TrailheadGesture {
    captured: bool,
    stopped: bool,
}

#[derive(Clone, Copy)]
struct MapGesture {
    rect: egui::Rect,
    pointer: Option<egui::Pos2>,
    support_under_pointer: Option<usize>,
    trailhead: TrailheadGesture,
    click_modifiers: Option<egui::Modifiers>,
}

struct WaitPlaque {
    message: String,
    target: Option<Target>,
}

impl TrailApp {
    pub(super) fn map(&mut self, ui: &mut egui::Ui) {
        let (rect, response) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        crate::witness::anchor(ui, Target::Map, response.rect);
        let regime = self.view.map_regime();
        if regime == self.map_regime {
            self.viewport = self
                .viewport
                .preserve_visible_extent(self.map_rect, rect, ENVELOPE);
        }
        self.map_rect = rect;
        self.map_regime = regime;
        self.water.begin(Domain::shelf(rect));
        let (legend_claims_pointer, legend_rect) = self.interact_trail_legend(ui, rect);
        self.apply_fit(rect, legend_rect);
        let pointer = (!legend_claims_pointer)
            .then(|| response.interact_pointer_pos())
            .flatten();
        let support_under_pointer =
            pointer.and_then(|pointer| self.editor_support_at(pointer, rect));
        let (excising_supports, annotating_supports) =
            support_modifiers(self.view.is_editing(), ui);
        let area_handles_enabled = self.area_handles_enabled();
        let resize_event = if legend_claims_pointer {
            ResizeEvent::None
        } else {
            self.area_handles
                .interact(self.viewport, ui, rect, &self.regions, area_handles_enabled)
        };
        if !legend_claims_pointer
            && !excising_supports
            && !annotating_supports
            && ui.input(|input| input.pointer.button_pressed(egui::PointerButton::Primary))
        {
            self.seize_editor_support(pointer, support_under_pointer, rect);
        }
        let trailhead_gesture = if legend_claims_pointer || self.area_handles.captured() {
            TrailheadGesture::default()
        } else {
            self.interact_trailhead(ui, rect)
        };
        let click_modifiers = (!legend_claims_pointer
            && response.clicked_by(egui::PointerButton::Primary))
        .then(|| primary_click_modifiers(ui, rect))
        .flatten();
        let editor_dragging = self
            .view
            .editor()
            .and_then(|editor| editor.drag.as_ref())
            .is_some();
        seize_map_cursor(
            ui,
            editor_dragging,
            support_under_pointer.is_some(),
            excising_supports || annotating_supports,
        );
        let before = self.viewport;
        let map_gesture_captured = self.region_draft.active()
            || self.boundary_draft.active()
            || self.area_handles.captured()
            || editor_dragging
            || (support_under_pointer.is_some() && (excising_supports || annotating_supports))
            || trailhead_gesture.captured;
        let moved = map::navigate_with(
            &mut self.viewport,
            ui,
            &response,
            rect,
            !map_gesture_captured,
            !legend_claims_pointer,
        );
        if moved {
            self.fit = Fit::None;
            if response.dragged() {
                self.water
                    .drag(rect, ui.input(|input| input.pointer.delta().y));
            } else {
                self.water.bump(rect);
            }
        }
        let (scribe_event, boundary_event) = self.interact_scribes(ui, &response, rect);
        self.paint_map_scene(ui, rect, legend_rect);

        self.settle_map_gestures(
            ui,
            &response,
            MapGesture {
                rect,
                pointer,
                support_under_pointer,
                trailhead: trailhead_gesture,
                click_modifiers,
            },
        );
        if before != self.viewport {
            ui.ctx().request_repaint();
        }
        self.handle_region_draft(ui.ctx(), &scribe_event);
        self.handle_area_resize(ui.ctx(), resize_event);
        self.handle_boundary(boundary_event);
        self.paint_map_wait(ui, rect);
    }

    fn map_wait(&self) -> Option<WaitPlaque> {
        if let Some(name) = &self.exporting {
            return Some(WaitPlaque {
                message: format!("Exporting {name}…"),
                target: None,
            });
        }
        if self
            .view
            .editor()
            .is_some_and(|editor| editor.realizing.is_some())
        {
            return Some(WaitPlaque {
                message: "Updating route…".to_owned(),
                target: None,
            });
        }
        if self.corpus.is_some() {
            return Some(WaitPlaque {
                message: self
                    .trail_data_status
                    .clone()
                    .unwrap_or_else(|| "Preparing trail network…".to_owned()),
                target: Some(Target::TrailDataWait),
            });
        }
        if let ForgePhase::Striking {
            progress, stopping, ..
        } = &self.forge_phase
        {
            return Some(WaitPlaque {
                message: if *stopping {
                    "Stopping trail search…".to_owned()
                } else {
                    search_progress_text(*progress)
                },
                target: Some(Target::SearchWait),
            });
        }
        None
    }

    fn paint_map_wait(&mut self, ui: &egui::Ui, map_rect: egui::Rect) {
        let Some(wait) = self.map_wait() else {
            return;
        };
        let painter = ui.painter_at(map_rect);
        let galley = painter.layout_no_wrap(
            wait.message.to_ascii_uppercase(),
            chrome::spatial_font(painter.ctx(), 10.5, egui::FontFamily::Monospace),
            chrome::HOT,
        );
        let size = galley.size() + vec2(18.0, 8.0);
        let plate = egui::Rect::from_center_size(
            egui::pos2(
                map_rect.center().x,
                size.y.mul_add(-0.5, map_rect.bottom() - 12.0),
            ),
            size,
        );
        let _fill = painter.rect_filled(plate, 1.0, chrome::SURFACE.gamma_multiply(0.96));
        let _stroke = painter.rect_stroke(
            plate,
            1.0,
            Stroke::new(1.0_f32, chrome::EDGE_STRONG),
            egui::StrokeKind::Inside,
        );
        painter.galley(plate.min + vec2(9.0, 4.0), galley, chrome::HOT);
        self.living_wait.claim(plate);
        if let Some(target) = wait.target {
            crate::witness::rect(ui.ctx(), target, plate);
        }
    }

    fn paint_map_scene(
        &mut self,
        ui: &egui::Ui,
        rect: egui::Rect,
        legend_rect: Option<egui::Rect>,
    ) {
        let canvas = ui.painter_at(rect);
        let frame = Frame::new(self.viewport, rect);
        let cartography = product_phase!(
            "map.cartographic_clock",
            self.cartography.observe(self.viewport, ui.ctx())
        );
        let annotations = product_phase!(
            "map.cartography",
            self.forge_cartography(&canvas, frame, cartography)
        );
        if let Some(sinew) = &mut self.sinew {
            product_phase!(
                "map.trail_context",
                sinew
                    .atlas
                    .paint_network(&canvas, frame, self.trail_coloring)
            );
        }
        product_phase!("map.live_areas", self.paint_live_area(&canvas, rect));
        let civic_labels = product_phase!(
            "map.civic_boundaries",
            civic_area::paint_boundaries(
                &canvas,
                frame,
                cartography.zoom,
                self.civic
                    .ready()
                    .map(|(slot, area)| (slot, Arc::clone(area))),
            )
        );
        product_phase!("map.privileged_trails", self.paint_trails(&canvas, rect));
        if self.shows_search_context() {
            self.paint_edicts(&canvas, rect);
        }
        if let Some(annotations) = annotations {
            product_phase!(
                "map.annotations",
                annotations.paint_with(&canvas, forge::parking)
            );
        }
        if self.shows_search_context() {
            self.paint_search_boundary(&canvas, rect);
        }
        product_phase!(
            "map.civic_labels",
            civic_area::paint_labels(&canvas, &civic_labels)
        );
        self.paint_profile_marker(&canvas, rect);
        self.paint_map_probe(&canvas, rect);
        if self.view.is_editing() {
            self.paint_support_points(&canvas, rect, legend_rect);
        } else if let Some(trailhead) = self.active_trailhead() {
            let (coord, seized) = self
                .trailhead_drag
                .as_ref()
                .map_or_else(|| (trailhead.coord(), false), |drag| (drag.preview, true));
            map::paint_start(&canvas, coord, self.viewport, rect, seized);
            let anchor = Frame::new(self.viewport, rect).screen_at(map::project_world(coord));
            crate::witness::rect(
                ui.ctx(),
                Target::TrailheadPin,
                egui::Rect::from_center_size(anchor, vec2(24.0, 24.0)),
            );
        }
        self.scale_bar.paint(&canvas, frame, ScaleStyle::Light);
        let _edge = canvas.rect_stroke(
            rect.shrink(0.5),
            0.0,
            Stroke::new(1.0_f32, chrome::EDGE_STRONG),
            egui::StrokeKind::Inside,
        );
        self.paint_map_header(&canvas, rect);
        self.paint_map_footer(&canvas, rect);
    }

    fn interact_trail_legend(
        &mut self,
        ui: &egui::Ui,
        rect: egui::Rect,
    ) -> (bool, Option<egui::Rect>) {
        let Some(sinew) = &mut self.sinew else {
            return (false, None);
        };
        let legend = sinew.atlas.show_legend(ui.ctx(), rect, self.trail_coloring);
        for (coloring, tab) in &legend.tabs {
            let target = coloring_target(*coloring);
            crate::witness::rect(ui.ctx(), target, *tab);
            if ui
                .input(|input| input.pointer.hover_pos())
                .is_some_and(|pointer| tab.contains(pointer))
            {
                self.water.hover(target, *tab);
            }
        }
        if let Some((coloring, tab)) = legend.clicked {
            self.trail_coloring = coloring;
            self.water.click(tab);
            ui.ctx().request_repaint();
        }
        let claims_pointer = ui.input(|input| {
            input
                .pointer
                .hover_pos()
                .zip(legend.rect)
                .is_some_and(|(pointer, legend)| legend.contains(pointer))
        });
        (claims_pointer, legend.rect)
    }

    fn paint_live_area(&self, painter: &egui::Painter, rect: egui::Rect) {
        if !self.regions.is_empty() || self.region_draft.active() {
            live_area::paint(
                painter,
                live_area::Scene {
                    viewport: self.viewport,
                    canvas: rect,
                    regions: &self.regions,
                    names: &self.region_names,
                    preview: self.region_draft.preview(self.viewport, rect),
                    adjustment: self.area_handles.preview(),
                    handles: self.area_handles_enabled(),
                },
            );
        }
    }

    const fn area_handles_enabled(&self) -> bool {
        self.sinew.is_some()
            && matches!(self.view, WorkbenchView::Browse)
            && self.corpus.is_none()
            && !self.forge_phase.active()
            && !self.region_draft.active()
            && !self.boundary_draft.active()
            && self.area_rename.is_none()
            && !self.trailhead_posture.placing()
            && self.trailhead_drag.is_none()
    }

    fn interact_scribes(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: egui::Rect,
    ) -> (RegionDraftEvent, BoundaryEvent) {
        (
            self.region_draft
                .interact(self.viewport, ui, response, rect),
            self.boundary_draft
                .interact(self.viewport, ui, response, rect),
        )
    }

    fn paint_search_boundary(&self, painter: &egui::Painter, rect: egui::Rect) {
        search_boundary::paint(
            painter,
            self.viewport,
            rect,
            self.library.search().boundary.as_ref(),
            self.boundary_draft.preview(),
        );
    }

    fn paint_profile_marker(&self, painter: &egui::Painter, rect: egui::Rect) {
        let Some(coord) = self.profile_cursor.marker else {
            return;
        };
        let center = Frame::new(self.viewport, rect).screen_at(map::project_world(coord));
        let _shadow = painter.circle_stroke(
            center,
            7.5,
            Stroke::new(4.2_f32, Color32::from_black_alpha(185)),
        );
        let _ring = painter.circle_stroke(center, 7.5, Stroke::new(2.3_f32, chrome::HOT));
    }

    fn paint_map_probe(&self, painter: &egui::Painter, rect: egui::Rect) {
        let Some(coord) = self.map_probe else {
            return;
        };
        let anchor = Frame::new(self.viewport, rect).screen_at(map::project_world(coord));
        if !rect.contains(anchor) {
            return;
        }
        let _shadow = painter.circle_filled(anchor, 6.0, Color32::from_black_alpha(190));
        let _dot = painter.circle_filled(anchor, 3.5, chrome::HOT);
        let plate = paint_coordinate_callout(painter, rect, anchor, coord);
        #[cfg(feature = "egui-test")]
        crate::witness::rect(painter.ctx(), Target::MapProbe, plate);
        #[cfg(not(feature = "egui-test"))]
        let _ = plate;
    }

    fn place_map_probe(&mut self, ctx: &egui::Context, coord: Coord) {
        let coordinates = coordinate_text(coord);
        self.map_probe = Some(coord);
        ctx.copy_text(coordinates.clone());
        self.status = format!("Coordinates copied: {coordinates}");
    }

    fn forge_cartography(
        &mut self,
        painter: &egui::Painter,
        frame: Frame,
        cartography: CartographicPlan,
    ) -> Option<Arc<AnnotationComposition>> {
        let Some(basemap) = &mut self.vector else {
            painter.rect_filled(frame.rect, 0.0, map::MAP_GROUND);
            return None;
        };
        basemap.survey_with_plan(frame, painter.ctx(), cartography);
        basemap.paint_paper(painter, frame);
        product_phase!(
            "cartography.vector_fills",
            basemap.paint_fills(painter, frame)
        );
        let relief = &self.relief;
        let parking = &self.parking;
        let revision = relief.revision().saturating_add(self.parking_revision);
        let annotations = product_phase!("cartography.compose_annotations", {
            basemap.compose_annotations_with(painter, frame, revision, |plan| {
                (relief.annotations(frame, plan.zoom), parking.visible(frame))
            })
        });
        let gaps = annotations.contour_gaps();
        product_phase!(
            "cartography.relief",
            self.relief.paint(painter, frame, gaps)
        );
        product_phase!(
            "cartography.vector_strokes",
            basemap.paint_strokes(painter, frame)
        );
        Some(annotations)
    }

    fn paint_trails(&mut self, painter: &egui::Painter, rect: egui::Rect) {
        let frame = Frame::new(self.viewport, rect);
        let focused_saved = match &self.view {
            WorkbenchView::Focus(Focus::Saved(id)) => Some(id.clone()),
            WorkbenchView::Browse
            | WorkbenchView::Focus(Focus::Candidate { .. })
            | WorkbenchView::Edit(_) => None,
        };
        let latched_painted = self.paint_latched_saved(painter, frame, focused_saved.as_ref());
        match &self.view {
            WorkbenchView::Edit(editor) => {
                if let Some(realization) = &editor.realization {
                    map::paint_route(
                        painter,
                        realization.graph(),
                        &realization.route,
                        self.viewport,
                        rect,
                        SELECTED_TRAIL_COLOR,
                        self.trail_coloring,
                    );
                }
            }
            WorkbenchView::Focus(Focus::Candidate { identity }) => {
                if let Some((graph, route)) = self.sinew.as_ref().map(|sinew| &sinew.graph).zip(
                    self.candidates
                        .as_ref()
                        .and_then(|run| run.slot(*identity).and_then(|slot| run.routes.get(slot))),
                ) {
                    map::paint_route(
                        painter,
                        graph,
                        route,
                        self.viewport,
                        rect,
                        SELECTED_TRAIL_COLOR,
                        self.trail_coloring,
                    );
                }
            }
            WorkbenchView::Focus(Focus::Saved(id)) => {
                if let Some(projection) =
                    self.saved_projections.get_mut(id).and_then(Option::as_mut)
                {
                    projection
                        .overlay
                        .paint(painter, frame, self.trail_coloring);
                }
            }
            WorkbenchView::Browse => {
                let hover_painted = self
                    .hovered_saved
                    .as_ref()
                    .filter(|id| !self.latched_saved.contains(id))
                    .and_then(|id| self.saved_projections.get_mut(id))
                    .and_then(Option::as_mut)
                    .is_some_and(|projection| {
                        projection.overlay.paint_hued(
                            painter,
                            frame,
                            map::candidate_color(self.latched_saved.len(), false),
                            1.0,
                        );
                        true
                    });
                if !latched_painted
                    && !hover_painted
                    && let Some(run) = &mut self.candidates
                {
                    run.overlay.paint(painter, frame, self.trail_coloring);
                }
            }
        }
    }

    fn paint_latched_saved(
        &mut self,
        painter: &egui::Painter,
        frame: Frame,
        skip: Option<&TrailId>,
    ) -> bool {
        let mut any_projection = false;
        for (ordinal, id) in self.latched_saved.iter().enumerate() {
            if skip == Some(id) {
                continue;
            }
            let Some(projection) = self.saved_projections.get_mut(id).and_then(Option::as_mut)
            else {
                continue;
            };
            projection.overlay.paint_hued(
                painter,
                frame,
                map::candidate_color(ordinal, false),
                if self.hovered_saved.as_ref() == Some(id) {
                    1.0
                } else {
                    0.5
                },
            );
            any_projection = true;
        }
        any_projection
    }

    fn paint_edicts(&self, painter: &egui::Painter, rect: egui::Rect) {
        let Some(sinew) = &self.sinew else {
            return;
        };
        for edge in self.edicts.required() {
            map::paint_edict(
                painter,
                &sinew.graph,
                edge,
                EdgeDisposition::Required,
                self.viewport,
                rect,
            );
        }
        for edge in self.edicts.forbidden() {
            map::paint_edict(
                painter,
                &sinew.graph,
                edge,
                EdgeDisposition::Forbidden,
                self.viewport,
                rect,
            );
        }
    }

    pub(super) const fn shows_search_context(&self) -> bool {
        matches!(
            self.view,
            WorkbenchView::Browse | WorkbenchView::Focus(Focus::Candidate { .. })
        )
    }

    fn settle_map_gestures(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        gesture: MapGesture,
    ) {
        let MapGesture {
            rect,
            pointer,
            support_under_pointer,
            trailhead,
            click_modifiers,
        } = gesture;
        if let Some(pointer) = pointer
            && let Some((slot, grab)) = self
                .view
                .editor()
                .and_then(|editor| editor.drag.as_ref())
                .map(|drag| (drag.slot, drag.grab))
        {
            self.preview_editor_support(
                map::coord_at(Frame::new(self.viewport, rect), pointer - grab),
                slot,
            );
        }
        if ui.input(|input| input.pointer.button_released(egui::PointerButton::Primary)) {
            self.finish_editor_drag();
        }
        if trailhead.stopped {
            self.finish_trailhead_drag(rect);
        }
        let alt_click = click_modifiers.is_some_and(|modifiers| modifiers.alt && !modifiers.shift)
            && !trailhead.captured;
        let annotation_click = self.view.is_editing()
            && click_modifiers.is_some_and(|modifiers| modifiers.alt && !modifiers.shift);
        let excision_click =
            self.view.is_editing() && click_modifiers.is_some_and(|modifiers| modifiers.shift);
        if annotation_click {
            if let Some(slot) = support_under_pointer {
                self.toggle_support_callout(ui.ctx(), slot);
            } else if let Some(pointer) = pointer {
                self.place_map_probe(
                    ui.ctx(),
                    map::coord_at(Frame::new(self.viewport, rect), pointer),
                );
            }
        } else if alt_click && let Some(pointer) = pointer {
            self.place_map_probe(
                ui.ctx(),
                map::coord_at(Frame::new(self.viewport, rect), pointer),
            );
        } else if excision_click {
            if let Some(slot) = support_under_pointer {
                self.excise_editor_support(slot);
            }
        } else if response.clicked()
            && self.view.is_editing()
            && support_under_pointer.is_none()
            && let Some(pointer) = pointer
        {
            self.place_editor_support(map::coord_at(Frame::new(self.viewport, rect), pointer));
        } else if response.clicked()
            && self.trailhead_posture.placing()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            self.place_trailhead(
                map::coord_at(Frame::new(self.viewport, rect), pointer),
                pointer,
            );
        } else if response.clicked_by(egui::PointerButton::Primary)
            && !trailhead.captured
            && !self.view.is_editing()
            && self.candidates.is_some()
            && self.shows_search_context()
            && !self.region_draft.active()
            && !self.boundary_draft.active()
            && let Some(pointer) = pointer
        {
            self.edict_segment(
                map::coord_at(Frame::new(self.viewport, rect), pointer),
                click_modifiers.is_some_and(|modifiers| modifiers.shift),
            );
        }
    }

    const fn trailhead_input_available(&self) -> bool {
        self.sinew.is_some()
            && !self.view.is_editing()
            && self.view.focus().is_none()
            && self.corpus.is_none()
            && !self.region_draft.active()
            && !self.boundary_draft.active()
    }

    fn interact_trailhead(&mut self, ui: &egui::Ui, rect: egui::Rect) -> TrailheadGesture {
        if !self.trailhead_input_available() {
            return TrailheadGesture::default();
        }
        let Some(coord) = self
            .trailhead_drag
            .as_ref()
            .map(|drag| drag.preview)
            .or_else(|| self.active_trailhead().map(Trailhead::coord))
        else {
            return TrailheadGesture::default();
        };
        let anchor = Frame::new(self.viewport, rect).screen_at(map::project_world(coord));
        let (pointer, pressed, released, down) = ui.input(|input| {
            (
                input.pointer.interact_pos(),
                input.pointer.button_pressed(egui::PointerButton::Primary),
                input.pointer.button_released(egui::PointerButton::Primary),
                input.pointer.button_down(egui::PointerButton::Primary),
            )
        });
        let hardware = chrome::ForgePin::new(anchor).size(chrome::MechanismSize::Medium);
        let hot = pointer.is_some_and(|pointer| hardware.grip().contains(pointer));
        if pressed
            && hot
            && let Some(pointer) = pointer
        {
            self.trailhead_posture = TrailheadPosture::Revealed;
            self.trailhead_drag = Some(TrailheadDrag {
                origin: coord,
                preview: coord,
                grab: pointer - anchor,
            });
        }
        if (down || released)
            && let (Some(drag), Some(pointer)) = (&mut self.trailhead_drag, pointer)
        {
            drag.preview = map::coord_at(Frame::new(self.viewport, rect), pointer - drag.grab);
        }
        let seized = self.trailhead_drag.is_some();
        if seized || hot {
            ui.ctx().set_cursor_icon(if seized {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
        TrailheadGesture {
            captured: hot || seized,
            stopped: seized && released,
        }
    }

    fn finish_trailhead_drag(&mut self, rect: egui::Rect) {
        let Some(drag) = self.trailhead_drag.take() else {
            return;
        };
        if drag.preview == drag.origin {
            return;
        }
        let pointer = Frame::new(self.viewport, rect).screen_at(map::project_world(drag.preview));
        self.place_trailhead(drag.preview, pointer);
    }

    fn seize_editor_support(
        &mut self,
        pointer: Option<egui::Pos2>,
        slot: Option<usize>,
        rect: egui::Rect,
    ) {
        let (Some(pointer), Some(slot), Some(editor)) = (pointer, slot, self.view.editor_mut())
        else {
            return;
        };
        let anchor = Frame::new(self.viewport, rect)
            .screen_at(map::project_world(editor.support_points[slot].coord()));
        editor.drag = Some(PinDrag {
            slot,
            before: editor.sketch(),
            grab: pointer - anchor,
        });
    }

    fn paint_map_header(&self, painter: &egui::Painter, rect: egui::Rect) {
        let text = if self.corpus.is_some() {
            None
        } else if self.sinew.is_none() {
            Some(self.status.to_ascii_uppercase())
        } else if self.region_draft.active() {
            Some("DRAW A MAP AREA".to_owned())
        } else if self.view.is_editing() {
            Some("TRAIL EDITOR".to_owned())
        } else if self.trailhead_posture.placing() {
            Some("CLICK A TRAIL TO PLACE THE TRAILHEAD".to_owned())
        } else if let Some((name, _)) = self.focus_summary() {
            Some(name.to_ascii_uppercase())
        } else if let Some(trail) = self
            .hovered_saved
            .as_ref()
            .and_then(|id| self.library.trail(id))
        {
            Some(trail.name.to_ascii_uppercase())
        } else if self.latched_saved.len() == 1 {
            self.library
                .trail(&self.latched_saved[0])
                .map(|trail| trail.name.to_ascii_uppercase())
        } else if !self.latched_saved.is_empty() {
            Some(format!("{} SAVED TRAILS", self.latched_saved.len()))
        } else if self.candidates.is_some() {
            Some("SEARCH RESULTS".to_owned())
        } else {
            None
        };
        let Some(text) = text else { return };
        let galley = painter.layout_no_wrap(
            text,
            chrome::spatial_font(painter.ctx(), 13.0, egui::FontFamily::Monospace),
            chrome::TEXT,
        );
        let plate = egui::Rect::from_min_size(
            rect.left_top() + vec2(12.0, 12.0),
            galley.size() + vec2(14.0, 8.0),
        );
        let _fill = painter.rect_filled(plate, 1.0, chrome::SURFACE.gamma_multiply(0.92));
        let _stroke = painter.rect_stroke(
            plate,
            1.0,
            Stroke::new(1.0_f32, chrome::EDGE),
            egui::StrokeKind::Inside,
        );
        painter.galley(plate.min + vec2(7.0, 4.0), galley, chrome::TEXT);
    }

    fn paint_map_footer(&self, painter: &egui::Painter, rect: egui::Rect) {
        let attribution = if self
            .vector
            .as_ref()
            .is_some_and(Basemap::has_presented_tiles)
        {
            "PROTOMAPS · © OPENSTREETMAP · "
        } else {
            ""
        };
        let footer = painter.layout_no_wrap(
            format!("{attribution}Z {:.2}", self.viewport.zoom.get()),
            chrome::spatial_font(painter.ctx(), 9.5, egui::FontFamily::Monospace),
            Color32::from_black_alpha(190),
        );
        let plate = egui::Rect::from_min_size(
            rect.right_bottom() - footer.size() - vec2(16.0, 13.0),
            footer.size() + vec2(10.0, 6.0),
        );
        let _ground = painter.rect_filled(plate, 1.0, Color32::from_white_alpha(150));
        painter.galley(
            plate.min + vec2(5.0, 3.0),
            footer,
            Color32::from_black_alpha(190),
        );
    }

    fn handle_region_draft(&mut self, ctx: &egui::Context, event: &RegionDraftEvent) {
        match event {
            RegionDraftEvent::None => {}
            RegionDraftEvent::Fault(fault) => {
                self.status.clear();
                self.status.push_str(fault);
            }
            RegionDraftEvent::Committed(bounds) => match SurveyRegion::new(*bounds) {
                Err(err) => {
                    self.status = format!("That map area cannot be used: {err:#}");
                    self.region_draft.arm();
                }
                Ok(region) if self.regions.iter().any(|known| known.id == region.id) => {
                    "That map area is already downloaded.".clone_into(&mut self.status);
                }
                Ok(region) => {
                    if let Err(err) = self.strike_corpus(ctx, TrailDataMutation::Add(*bounds)) {
                        self.status = format!("Could not add that map area: {err:#}");
                        self.region_draft.arm();
                    } else {
                        self.regions.push(region);
                        "Map area selected. Downloading its trails…".clone_into(&mut self.status);
                    }
                }
            },
        }
    }

    fn handle_area_resize(&mut self, ctx: &egui::Context, event: ResizeEvent) {
        match event {
            ResizeEvent::None => {}
            ResizeEvent::Fault(fault) => fault.clone_into(&mut self.status),
            ResizeEvent::Committed { id, before, bounds } => {
                let Some(slot) = self.regions.iter().position(|region| region.id == id) else {
                    "That map area no longer exists.".clone_into(&mut self.status);
                    return;
                };
                debug_assert_eq!(self.regions[slot].bounds, before);
                let replacement = match SurveyRegion::new(bounds) {
                    Ok(replacement) => replacement,
                    Err(err) => {
                        self.status = format!("That map area cannot be resized: {err:#}");
                        return;
                    }
                };
                if self
                    .regions
                    .iter()
                    .enumerate()
                    .any(|(known, region)| known != slot && region.id == replacement.id)
                {
                    "That resize would duplicate another map area.".clone_into(&mut self.status);
                    return;
                }
                if let Err(err) = self.strike_corpus(
                    ctx,
                    TrailDataMutation::Replace {
                        id: id.clone(),
                        bounds,
                    },
                ) {
                    self.status = format!("Could not resize that map area: {err:#}");
                    return;
                }
                self.regions[slot] = replacement.clone();
                if let Some(name) = self.region_names.remove(&id) {
                    let _prior = self.region_names.insert(replacement.id, name);
                }
                "Map area resized. Updating its trails…".clone_into(&mut self.status);
            }
        }
    }

    fn handle_boundary(&mut self, event: BoundaryEvent) {
        match event {
            BoundaryEvent::None => {}
            BoundaryEvent::Fault(fault) => {
                self.status = fault;
                self.boundary_draft.arm();
            }
            BoundaryEvent::Committed(boundary) => {
                self.library.search_mut().boundary = Some(boundary);
                self.mark_library_dirty();
                self.schedule_revision();
                "Search area set. Routes will remain inside the boundary."
                    .clone_into(&mut self.status);
            }
        }
    }

    fn place_trailhead(&mut self, requested: Coord, pointer: egui::Pos2) {
        let Some(sinew) = &self.sinew else {
            "Trail network is still preparing.".clone_into(&mut self.status);
            return;
        };
        let vertex = match self.library.search().bind_trailhead(
            TrailheadTarget::Place(requested),
            &sinew.graph,
            &sinew.finder_index,
            &self.defaults,
            TRAILHEAD_SNAP_M,
        ) {
            Ok(vertex) => vertex,
            Err(error) => {
                self.status = format!("Cannot place trailhead: {error}.");
                return;
            }
        };
        let coord = sinew.graph.vertices[vertex.0].coord;
        let distance_m = requested.haversine_m(coord);
        let Some(trailhead) = Trailhead::forge(coord) else {
            "That trailhead cannot be used.".clone_into(&mut self.status);
            return;
        };
        self.library.search_mut().trailhead = Some(trailhead);
        self.trailhead_posture = TrailheadPosture::Revealed;
        self.trailhead_drag = None;
        self.inscribe_library();
        self.schedule_revision();
        self.status = if distance_m < 20.0 {
            "Trailhead set.".to_owned()
        } else {
            format!("Trailhead set; snapped {distance_m:.0} m to the trail.")
        };
        self.water.click(
            chrome::ForgePin::new(pointer)
                .size(chrome::MechanismSize::Medium)
                .grip(),
        );
    }

    fn editor_support_at(&self, pointer: egui::Pos2, rect: egui::Rect) -> Option<usize> {
        self.view
            .editor()?
            .support_points
            .iter()
            .enumerate()
            .rev()
            .find_map(|(slot, support)| {
                let anchor =
                    Frame::new(self.viewport, rect).screen_at(map::project_world(support.coord()));
                chrome::ForgePin::new(anchor)
                    .size(chrome::MechanismSize::Medium)
                    .grip()
                    .contains(pointer)
                    .then_some(slot)
            })
    }

    fn paint_support_points(
        &self,
        painter: &egui::Painter,
        rect: egui::Rect,
        legend_rect: Option<egui::Rect>,
    ) {
        let Some(editor) = self.view.editor() else {
            return;
        };
        let (excising, hover_pointer) = painter
            .ctx()
            .input(|input| (input.modifiers.shift, input.pointer.hover_pos()));
        for (slot, support) in editor.support_points.iter().enumerate() {
            let anchor =
                Frame::new(self.viewport, rect).screen_at(map::project_world(support.coord()));
            let hardware = chrome::ForgePin::new(anchor).size(chrome::MechanismSize::Medium);
            if editor.coordinate_callouts[slot] {
                let plate = paint_coordinate_callout(painter, rect, anchor, support.coord());
                #[cfg(feature = "egui-test")]
                crate::witness::rect(painter.ctx(), Target::SupportCallout(slot), plate);
                #[cfg(not(feature = "egui-test"))]
                let _ = plate;
            }
            let hot = hover_pointer.is_some_and(|pointer| hardware.grip().contains(pointer));
            let hardware = hardware.inscription(if excising {
                chrome::Symbol::Remove.glyph().to_string()
            } else {
                slot.to_string()
            });
            let hardware = if excising {
                hardware.inscription_size(17.0)
            } else {
                hardware
            };
            hardware.paint(
                painter,
                editor.drag.as_ref().is_some_and(|drag| drag.slot == slot) || (excising && hot),
            );
            #[cfg(feature = "egui-test")]
            crate::witness::rect(painter.ctx(), Target::Support(slot), hardware.grip());
            if let Some(fault) = editor
                .fault
                .as_ref()
                .filter(|fault| fault.support_slot == Some(slot))
            {
                let plate = paint_support_fault(painter, rect, legend_rect, anchor, &fault.message);
                #[cfg(feature = "egui-test")]
                crate::witness::rect(painter.ctx(), Target::SupportFault(slot), plate);
                #[cfg(not(feature = "egui-test"))]
                let _ = plate;
            }
        }
    }

    fn apply_fit(&mut self, rect: egui::Rect, legend: Option<egui::Rect>) {
        let viewport = match &self.fit {
            Fit::Graph => self
                .sinew
                .as_ref()
                .map(|sinew| map::fit_coords(sinew.atlas.bounds.corners, rect)),
            Fit::Regions => Some(map::fit_coords(
                self.regions.iter().flat_map(|region| {
                    let bounds = region.bounds;
                    [
                        Coord::new(bounds.west, bounds.south),
                        Coord::new(bounds.east, bounds.north),
                    ]
                }),
                rect,
            )),
            Fit::Candidate { identity } => self
                .candidates
                .as_ref()
                .and_then(|run| run.slot(*identity).and_then(|slot| run.previews.get(slot)))
                .map(|preview| preview.bounds.focus(rect, legend)),
            Fit::Saved(id) => self
                .saved_projections
                .get(id)
                .and_then(Option::as_ref)
                .map(|projection| projection.miniature.bounds.focus(rect, legend)),
            Fit::Civic(key) => self
                .civic
                .area(key)
                .map(|area| map::fit_coords(area.bounds.fit_points(), rect)),
            Fit::None => None,
        };
        if let Some(viewport) = viewport {
            self.viewport = viewport;
            self.fit = Fit::None;
        }
    }
}

fn support_modifiers(editing: bool, ui: &egui::Ui) -> (bool, bool) {
    let modifiers = ui.input(|input| input.modifiers);
    (
        editing && modifiers.shift,
        editing && modifiers.alt && !modifiers.shift,
    )
}

fn seize_map_cursor(ui: &egui::Ui, dragging: bool, over_support: bool, modified: bool) {
    if dragging {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if over_support {
        ui.ctx().set_cursor_icon(if modified {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::Grab
        });
    }
}

fn primary_click_modifiers(ui: &egui::Ui, rect: egui::Rect) -> Option<egui::Modifiers> {
    ui.input(|input| {
        input.events.iter().rev().find_map(|event| match event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            } if rect.contains(*pos) => Some(*modifiers),
            _ => None,
        })
    })
}

const fn coloring_target(coloring: map::TrailColoring) -> Target {
    match coloring {
        map::TrailColoring::Class => Target::LegendClass,
        map::TrailColoring::Formality => Target::LegendFormality,
        map::TrailColoring::Terrain => Target::LegendTerrain,
    }
}

fn paint_coordinate_callout(
    painter: &egui::Painter,
    map_rect: egui::Rect,
    anchor: egui::Pos2,
    coord: Coord,
) -> egui::Rect {
    let galley = painter.layout_no_wrap(
        coordinate_text(coord),
        chrome::spatial_font(painter.ctx(), 11.0, egui::FontFamily::Monospace),
        chrome::TEXT,
    );
    let size = galley.size() + vec2(10.0, 6.0);
    let top = if anchor.y - size.y - 17.0 >= map_rect.top() + 4.0 {
        anchor.y - size.y - 17.0
    } else {
        anchor.y + 17.0
    };
    let left = size
        .x
        .mul_add(-0.5, anchor.x)
        .clamp(map_rect.left() + 4.0, map_rect.right() - size.x - 4.0);
    let plate = egui::Rect::from_min_size(egui::pos2(left, top), size);
    let tether = if plate.center().y < anchor.y {
        plate.center_bottom()
    } else {
        plate.center_top()
    };
    painter.line_segment([tether, anchor], Stroke::new(1.0_f32, chrome::EDGE_STRONG));
    let _fill = painter.rect_filled(plate, 1.0, chrome::SURFACE.gamma_multiply(0.96));
    let _stroke = painter.rect_stroke(
        plate,
        1.0,
        Stroke::new(1.0_f32, chrome::EDGE_STRONG),
        egui::StrokeKind::Inside,
    );
    painter.galley(plate.min + vec2(5.0, 3.0), galley, chrome::TEXT);
    plate
}

fn paint_support_fault(
    painter: &egui::Painter,
    map_rect: egui::Rect,
    legend_rect: Option<egui::Rect>,
    anchor: egui::Pos2,
    message: &str,
) -> egui::Rect {
    let wrap_width = (map_rect.width() - 24.0).clamp(96.0, 220.0);
    let galley = painter.layout(
        message.to_owned(),
        chrome::spatial_font(painter.ctx(), 11.0, egui::FontFamily::Monospace),
        chrome::HOT,
        wrap_width,
    );
    let size = galley.size() + vec2(12.0, 8.0);
    let top = if anchor.y - size.y - 19.0 >= map_rect.top() + 4.0 {
        anchor.y - size.y - 19.0
    } else {
        anchor.y + 19.0
    };
    let mut left = size
        .x
        .mul_add(-0.5, anchor.x)
        .clamp(map_rect.left() + 4.0, map_rect.right() - size.x - 4.0);
    let mut plate = egui::Rect::from_min_size(egui::pos2(left, top), size);
    if let Some(legend) = legend_rect.filter(|legend| legend.expand(4.0).intersects(plate)) {
        left = (legend.left() - size.x - 6.0).max(map_rect.left() + 4.0);
        plate = egui::Rect::from_min_size(egui::pos2(left, top), size);
    }
    let tether = if plate.center().y < anchor.y {
        plate.center_bottom()
    } else {
        plate.center_top()
    };
    painter.line_segment([tether, anchor], Stroke::new(1.5, chrome::HOT));
    let _fill = painter.rect_filled(plate, 1.0, chrome::SURFACE.gamma_multiply(0.98));
    let _stroke = painter.rect_stroke(
        plate,
        1.0,
        Stroke::new(1.5, chrome::HOT),
        egui::StrokeKind::Inside,
    );
    painter.galley(plate.min + vec2(6.0, 4.0), galley, chrome::HOT);
    plate
}
