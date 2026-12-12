use anyhow::{Context as _, Result};
use crossbeam_channel::TryRecvError;
use egui::Context;
use eternalist_apps::{
    NativeWake,
    responsiveness::{Drain, SupersedingReceiver, superseding_channel},
};
use std::{path::PathBuf, thread};
use trailgen_core::source::GeoBounds;
use trailgen_data::{Event as EngineEvent, Summary, Surveyor};

fn progress_status(event: &EngineEvent, upgrading: bool) -> String {
    let message = match event {
        EngineEvent::Locating => "Finding the map area…".to_owned(),
        EngineEvent::Located(_) => "Map area found.".to_owned(),
        EngineEvent::Ranging { .. } => "Downloading trails…".to_owned(),
        EngineEvent::Downloaded { .. } => "Trail download complete.".to_owned(),
        EngineEvent::Upgrading => {
            return "Updating the trail index for this Trailgen version…".to_owned();
        }
        EngineEvent::DownloadingTerrain { tile, total } => {
            format!("Downloading topography… tile {tile}/{total}")
        }
        EngineEvent::Elevating { complete, total } => {
            format!("Preparing topography… {complete}/{total}")
        }
        EngineEvent::Indexing => "Preparing trails…".to_owned(),
        EngineEvent::Ready(summary) => {
            format!("Trail data ready in {} map area(s).", summary.regions.len())
        }
    };
    if upgrading {
        format!("Updating the trail index for this Trailgen version. {message}")
    } else {
        message
    }
}

pub enum Mutation {
    Add(GeoBounds),
    Remove(String),
    Replace { id: String, bounds: GeoBounds },
    Refresh,
    Restore,
}

pub enum Event {
    Progress(String),
    Ready(Option<Summary>),
    Fault(String),
}

pub struct TrailData {
    events: SupersedingReceiver<Event>,
    _thread: thread::JoinHandle<()>,
}

impl TrailData {
    pub fn poll(&self, ctx: &Context, drain: &mut Drain) -> Option<Event> {
        let event = drain.take(|| match self.events.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Event::Fault(
                "The trail worker stopped unexpectedly.".to_owned(),
            )),
        });
        if !self.events.channel().is_empty() {
            ctx.request_repaint();
        }
        event
    }

    pub fn spawn(ctx: &Context, project: PathBuf, mutation: Mutation) -> Result<Self> {
        // Raster progress may arrive faster than the display. A terminal
        // verdict supersedes any remaining progress and is always the last offer.
        let (events_tx, events) = superseding_channel();
        let wake = NativeWake::from_context(ctx);
        let thread = thread::Builder::new()
            .name("trail-corpus-mutation".to_owned())
            .spawn(move || {
                let surveyor = Surveyor::default();
                let mut upgrading = false;
                let mut progress = |event| {
                    if matches!(&event, trailgen_data::Event::Ready(_)) {
                        return;
                    }
                    upgrading |= matches!(event, EngineEvent::Upgrading);
                    if events_tx
                        .offer(Event::Progress(progress_status(&event, upgrading)))
                        .is_ok()
                    {
                        let _woken = wake.request_foreground_repaint();
                    }
                };
                let result = match mutation {
                    Mutation::Add(bounds) => surveyor
                        .add_region(&project, bounds, &mut progress)
                        .map(Some),
                    Mutation::Remove(id) => surveyor.remove_region(&project, &id, &mut progress),
                    Mutation::Replace { id, bounds } => surveyor
                        .replace_region(&project, &id, bounds, &mut progress)
                        .map(Some),
                    Mutation::Refresh => surveyor.refresh(&project, &mut progress),
                    Mutation::Restore => surveyor
                        .open_corpus(&project, true, &mut progress)
                        .map(|corpus| Some(corpus.summary)),
                };
                let event = match result {
                    Ok(summary) => Event::Ready(summary),
                    Err(err) => Event::Fault(format!("{err:#}")),
                };
                let _sent = events_tx.offer(event);
                let _woken = wake.request_foreground_repaint();
            })
            .context("spawn trail-data surveyor")?;
        Ok(Self {
            events,
            _thread: thread,
        })
    }
}
