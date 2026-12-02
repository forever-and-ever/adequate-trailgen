use crate::{
    ProjectIntent,
    application_paths::{ApplicationPaths, PRODUCT},
    projects::Workbench,
    trail_map::TrailMapGpu,
};
use anyhow::Result;
use eternalist_apps::{
    Capabilities, Ingress, NativeApp, ProductIdentity, WindowSpec,
    egui_wgpu::{Renderer, wgpu},
};
use eternalist_cartography::Basemap;
use std::time::Instant;

pub fn run(
    ingress: Ingress,
    ctx: egui::Context,
    intent: ProjectIntent,
    offline: bool,
) -> Result<()> {
    eternalist_apps::run_with(ingress, ctx, |ctx, _ingress| {
        let bootstrap =
            tracing::info_span!(target: "eternalist::startup", "application.bootstrap").entered();
        let application_paths = ApplicationPaths::discover()?;
        let app = Workbench::launch(ctx, application_paths, intent, offline)?;
        drop(bootstrap);
        Ok(app)
    })
}

impl NativeApp for Workbench {
    const PRODUCT: ProductIdentity = PRODUCT;
    const RELEASE: &'static str = env!("CARGO_PKG_VERSION");
    const WINDOW: WindowSpec = WindowSpec::new("trailgen · trail workbench", [1_440.0, 920.0]);
    const CRASH_REPORTS: bool = true;
    const SINGLE_INSTANCE: bool = true;

    fn window_title(&self) -> String {
        Self::window_title(self)
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        self.pulse(ui);
    }

    fn service_deadline(&self, now: Instant) -> Option<Instant> {
        self.next_service_deadline(now)
    }

    fn service_deadline_reached(&mut self, now: Instant) -> bool {
        self.service_reached(now)
    }

    fn after_present(&mut self) -> bool {
        self.settle()
    }

    fn water(
        &mut self,
        ctx: &egui::Context,
        pixels_per_point: f32,
        tooltip_rects: &[egui::Rect],
    ) -> brass_poolrooms::water::Frame {
        self.water_frame(ctx, pixels_per_point, tooltip_rects)
    }

    fn register_gpu(
        renderer: &mut Renderer,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        capabilities: Capabilities,
    ) {
        Basemap::install_gpu(
            &mut renderer.callback_resources,
            device,
            format,
            capabilities,
        );
        let _prior = renderer
            .callback_resources
            .insert(TrailMapGpu::new(device, format));
    }

    #[cfg(feature = "egui-test")]
    type Observation = crate::witness::State;

    #[cfg(feature = "egui-test")]
    fn observe(&self, text_edit_focused: bool) -> Self::Observation {
        self.witness_state(text_edit_focused)
    }
}
