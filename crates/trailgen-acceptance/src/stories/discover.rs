use std::{collections::BTreeSet, path::Path, time::Duration};

use egui_tester::{
    Button, Frame, Key, Modifiers, Motion, PixelRegion, ProbeFrame, Result, Wheel, demand,
};

use crate::harness::{
    DataMode, Harness, RunClass, Target, TargetClass, TrailStory, durable_budget, first_anchor,
    instant_budget, map_pixel, read_json, screen_point,
};
use crate::interactions::{create_project, lasso_boundary, reveal_inspector_target};
use crate::observation::{
    AreaCorner, CorpusPhase, Observation, SearchPhase, TrailColoring, View, Workspace, shows,
};

const ROOT: &str = "/test/discover-loop";
const AREA_NAME: &str = "West Ridge";
const BASE_PACE_KMH: f64 = 6.2;

pub fn run(harness: &Harness<'_>) -> Result<()> {
    harness.testbed.retain_on_failure("discover-loop")?;
    let app = harness.launch_gui(None, DataMode::FixtureProviders, RunClass::Functional)?;
    let mut story = harness.story(&app, RunClass::Functional)?;

    create_project(&mut story, "Discover Loop", "/test")?;
    acquire_region(&mut story)?;
    exercise_command_guide(&mut story, harness.artifacts)?;
    find_and_keep(&mut story)?;
    let probe = story
        .frame()?
        .state
        .map
        .and_then(|map| map.probe)
        .ok_or_else(|| egui_tester::Error::Verdict {
            detail: "coordinate probe disappeared before clipboard verification".to_owned(),
        })?;
    let expected_clipboard = format!("{:.7}, {:.7}", probe[1], probe[0]);
    let clipboard = harness.clipboard_text()?;
    demand(
        clipboard == expected_clipboard,
        format!("coordinate probe copied {clipboard:?} instead of {expected_clipboard:?}"),
    )?;
    verify_configuration(harness)?;
    add_civic_area(&mut story, harness)?;
    harness.fixtures.assert_harvested()?;
    verify_discovery(harness)?;

    if let Some(artifacts) = harness.artifacts {
        story
            .capture()?
            .save_png(artifacts.join("story-1-discover.png"))?;
    }
    app.terminate()?;
    drop(story);
    drop(app);

    exercise_map_area_lifecycle(harness)?;
    verify_offline_upgrade(harness)
}

fn verify_offline_upgrade(harness: &Harness<'_>) -> Result<()> {
    const INDEX: &str = "discover-loop/cache/trails.json";
    demand(
        region_ledger(harness)?.len() == 2,
        "map-area add/resize transaction did not survive process exit",
    )?;
    let current = read_json(harness.testbed, INDEX)?;
    // Keep the inputs and user data, but leave a receipt from a different recipe.
    let _obsolete = harness.testbed.write_private(INDEX, br#"{"schema":1}"#)?;

    let signature = reopen_saved_walk(harness)?;
    demand(
        read_json(harness.testbed, INDEX)? == current,
        "offline rebuild did not reproduce the committed corpus",
    )?;
    // Insignificant JSON whitespace distinguishes reuse from a silent rewrite.
    let mut marked = harness.testbed.read_private(INDEX)?;
    marked.push(b'\n');
    let _marked = harness.testbed.write_private(INDEX, &marked)?;
    demand(
        reopen_saved_walk(harness)? == signature,
        "the next opening rebound the saved design to a different walk",
    )?;
    demand(
        harness.testbed.read_private(INDEX)? == marked,
        "the next opening rebuilt an intact corpus",
    )
}

fn reopen_saved_walk(harness: &Harness<'_>) -> Result<u64> {
    let restarted = harness.launch_gui(Some(ROOT), DataMode::Offline, RunClass::Functional)?;
    let mut story = harness.story(&restarted, RunClass::Functional)?;
    let restored = story.wait_within(
        Duration::from_secs(30),
        shows::workspace(Workspace::Trail)
            & shows::corpus(CorpusPhase::Idle)
            & shows::view(View::Browse)
            & shows::library(1)
            & shows::areas(2)
            & shows::civic(1, 1)
            & shows::basemap_tiles_at_least(1)
            & shows::coloring(TrailColoring::Terrain)
            & shows::base_pace(BASE_PACE_KMH),
    )?;
    demand(
        restored.anchor(&Target::TrailheadPin.to_string()).is_none(),
        "neutral restart painted the durable Finder trailhead pin",
    )?;
    let trail = first_anchor(
        &restored,
        TargetClass::LibraryTrail,
        "restored Library row vanished",
    )?;
    let _opened = focus_library_trail(&mut story, &trail)?;
    reveal_inspector_target(&mut story, Target::FocusEdit)?;
    let bound = story
        .click(Target::FocusEdit)?
        .until(
            shows::editor_origin(crate::observation::EditorOrigin::Saved) & shows::editor_ready(),
        )?
        .into_value();
    restarted.terminate()?;
    bound
        .state
        .editor
        .as_ref()
        .and_then(|editor| editor.route_signature)
        .ok_or_else(|| crate::harness::verdict("the kept trail did not bind to the offline corpus"))
}

fn exercise_command_guide(
    story: &mut TrailStory<'_, '_>,
    artifacts: Option<&std::path::Path>,
) -> Result<()> {
    let controls = story.wait(shows::workspace(Workspace::Trail))?;
    verify_application_header(&controls)?;
    let baseline = neutral_capture(story)?;
    let opened = story
        .click("eternalist.application.help")?
        .until(shows::command_guide(true))?;
    let card = opened
        .value()
        .anchor("eternalist.command-guide.body")
        .ok_or_else(|| crate::harness::verdict("command guide omitted its card anchor"))?
        .clone();
    // A completed wgpu present can precede X11 capture visibility; the tester
    // needs a capturable-presentation endpoint before this fence can collapse.
    let visible = story
        .session()
        .wait_changed(&baseline, 0.20, 8, Duration::from_secs(2))?;
    demand(
        baseline.difference_region(&visible, PixelRegion::anchor(&card), 8)? >= 0.20,
        "the shortcut guide was witnessed open but produced no modal presentation",
    )?;
    if let Some(artifacts) = artifacts {
        visible.save_png(artifacts.join("story-1-command-guide.png"))?;
    }
    let map_before_scroll = opened
        .value()
        .state
        .map
        .ok_or_else(|| crate::harness::verdict("command guide obscured the map witness"))?;
    let body = opened
        .value()
        .anchor("eternalist.command-guide.body")
        .ok_or_else(|| crate::harness::verdict("command guide omitted its scroll body"))?
        .clone();
    let blocked_scroll = story
        .wheel(body.center(), 4, Wheel::default())?
        .next_frame()?
        .into_value();
    demand(
        blocked_scroll.state.guide_open && blocked_scroll.state.map == Some(map_before_scroll),
        format!(
            "guide scroll escaped into the map: before {map_before_scroll:?}, after {:?}",
            blocked_scroll.state.map
        ),
    )?;
    let scrolled = story.session().wait_changed_region(
        &visible,
        PixelRegion::anchor(&body),
        0.04,
        8,
        Duration::from_secs(2),
    )?;
    demand(
        visible.difference_region(&scrolled, PixelRegion::anchor(&body), 8)? >= 0.04,
        "mouse wheel left the command-guide body visibly unchanged",
    )?;
    let blocked = story
        .chord(Modifiers::ALT, Key::Character('p'))?
        .next_frame()?
        .into_value();
    demand(
        blocked.state.guide_open && blocked.state.workspace == Workspace::Trail,
        "Alt+P escaped through the open command guide",
    )?;
    let _closed = story.key(Key::Escape)?.until(shows::command_guide(false))?;

    verify_panel_traversal(story)
}

fn verify_application_header(controls: &ProbeFrame<Observation>) -> Result<()> {
    let header = controls
        .anchor("eternalist.application.header")
        .ok_or_else(|| crate::harness::verdict("application omitted its header geometry"))?;
    let help = controls
        .anchor("eternalist.application.help")
        .ok_or_else(|| crate::harness::verdict("application omitted its Help actuator"))?;
    let settings = controls
        .anchor("eternalist.settings.open")
        .ok_or_else(|| crate::harness::verdict("application omitted its Settings actuator"))?;
    let name = controls
        .anchor("eternalist.application.name")
        .ok_or_else(|| crate::harness::verdict("application omitted its name"))?;
    let projects = controls
        .anchor(&Target::Panel("projects").to_string())
        .ok_or_else(|| crate::harness::verdict("application omitted its Projects panel"))?;
    demand(
        name.rect[2] <= help.rect[0]
            && help.rect[2] <= settings.rect[0]
            && settings.rect[0] - help.rect[2] <= 24.0
            && (help.rect[1] - settings.rect[1]).abs() <= 1.0
            && (help.rect[3] - settings.rect[3]).abs() <= 1.0
            && settings.rect[2] >= header.rect[2] - 0.5
            && header.rect[2] <= projects.rect[2] + 2.0
            && settings.rect[3] <= projects.rect[1],
        format!(
            "application header {:?} did not oppose {:?} and right-justified {:?} {:?} above Projects {:?}",
            header.rect, name.rect, help.rect, settings.rect, projects.rect
        ),
    )
}

fn verify_panel_traversal(story: &mut TrailStory<'_, '_>) -> Result<()> {
    let library = Target::Panel("library").to_string();
    let _next_panel = story.chord(Modifiers::CTRL, Key::Tab)?.next_frame()?;
    let _library_focused = story.wait_stable(
        Duration::from_secs(5),
        Duration::from_millis(80),
        "Control+Tab focused the next inspector panel",
        move |frame| frame.focused_anchor(&library).map(|_| ()),
    )?;
    let details = Target::Panel("trail-details").to_string();
    let _next_panel = story.chord(Modifiers::CTRL, Key::Tab)?.next_frame()?;
    let _details_focused = story.wait_stable(
        Duration::from_secs(5),
        Duration::from_millis(80),
        "Control+Tab focused the following inspector panel",
        move |frame| frame.focused_anchor(&details).map(|_| ()),
    )?;
    let library = Target::Panel("library").to_string();
    let _previous_panel = story
        .chord(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab)?
        .next_frame()?;
    let _library_focused = story.wait_stable(
        Duration::from_secs(5),
        Duration::from_millis(80),
        "Control+Shift+Tab focused the previous inspector panel",
        move |frame| frame.focused_anchor(&library).map(|_| ()),
    )?;
    Ok(())
}

fn add_civic_area(story: &mut TrailStory<'_, '_>, harness: &Harness<'_>) -> Result<()> {
    reveal_civic_search(story)?;
    let baseline = story.wait(shows::civic(0, 0) & shows::map())?;
    let baseline_map = baseline
        .state
        .map
        .ok_or_else(|| crate::harness::verdict("civic story omitted its baseline viewport"))?;
    let _suggested = story
        .replace_text(
            Target::CivicSearch,
            "brooklyn borough",
            shows::text_focused(),
        )?
        .until(shows::civic_suggestions_at_least(1))?;
    let prepared = story
        .key(Key::Return)?
        .until(shows::civic(1, 0) & shows::civic_preparing(1))?
        .into_value();
    let after_add = prepared
        .state
        .map
        .ok_or_else(|| crate::harness::verdict("civic addition withdrew the map"))?;
    demand(
        near_map(after_add.center, baseline_map.center)
            && (after_add.world_points - baseline_map.world_points).abs() <= 1.0e-6,
        format!("adding a civic area moved the viewport from {baseline_map:?} to {after_add:?}"),
    )?;
    let _ready = story.wait_within(Duration::from_secs(10), shows::civic(1, 1))?;
    verify_civic_persistence(story, harness)?;

    reveal_civic_target(story, Target::CivicArea(0))?;
    let before_fit = neutral_capture(story)?;
    let fitted = story
        .click(Target::CivicArea(0))?
        .until(shows::condition("a fitted civic viewport", move |state| {
            state.map.as_ref().is_some_and(|map| {
                !near_map(map.center, baseline_map.center)
                    || (map.world_points - baseline_map.world_points).abs() > 1.0e-6
            })
        }))?
        .into_value();
    let map = fitted
        .anchor(&Target::Map.to_string())
        .ok_or_else(|| crate::harness::verdict("fitted civic view omitted its map anchor"))?;
    let region = PixelRegion::anchor(map);
    let frame = story.session().wait_changed_region(
        &before_fit,
        region,
        0.05,
        8,
        Duration::from_secs(3),
    )?;
    let ink = civic_ink(&frame, region)?;
    demand(
        ink >= 80,
        format!("fitted Brooklyn boundary rendered only {ink} magenta pixels"),
    )?;
    if let Some(artifacts) = harness.artifacts {
        frame.save_png(artifacts.join("story-1-civic-boundary.png"))?;
    }
    Ok(())
}

fn reveal_civic_search(story: &mut TrailStory<'_, '_>) -> Result<()> {
    reveal_inspector_target(story, Target::CivicSearch)
}

fn reveal_civic_target(story: &mut TrailStory<'_, '_>, target: Target) -> Result<()> {
    reveal_inspector_target(story, target)
}

fn focus_library_trail(
    story: &mut TrailStory<'_, '_>,
    trail: &egui_tester::Anchor,
) -> Result<crate::harness::TrailFrame> {
    reveal_inspector_target(story, trail.name.as_str())?;
    Ok(story
        .click(trail.name.as_str())?
        .until(shows::view(View::FocusSaved))?
        .into_value())
}

fn civic_ink(frame: &Frame, region: PixelRegion) -> Result<usize> {
    let crop = frame.crop(region)?;
    Ok(crop
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| {
            pixel[0] >= 140
                && pixel[0].saturating_sub(pixel[1]) >= 45
                && pixel[2].saturating_sub(pixel[1]) >= 25
        })
        .count())
}

fn verify_civic_persistence(story: &TrailStory<'_, '_>, harness: &Harness<'_>) -> Result<()> {
    story.session().application().wait_until(
        Duration::from_secs(3),
        "Brooklyn to reach the durable civic-area index",
        || {
            Ok(harness
                .testbed
                .read_private("discover-loop/civic/index.json")
                .is_ok())
        },
    )?;
    let index = read_json(harness.testbed, "discover-loop/civic/index.json")?;
    demand(
        index["areas"]
            .as_array()
            .is_some_and(|areas| areas.len() == 1 && areas[0]["name"].as_str() == Some("Brooklyn")),
        "Brooklyn did not reach the durable civic-area index",
    )?;
    let snapshot = harness
        .testbed
        .read_private("discover-loop/civic/shapes/nyc-3.json.zst")?;
    demand(
        !snapshot.is_empty(),
        "Brooklyn civic-area snapshot was not persisted",
    )
}

fn exercise_map_area_lifecycle(harness: &Harness<'_>) -> Result<()> {
    let app = harness.launch_gui(
        Some(ROOT),
        DataMode::FixtureProviders,
        RunClass::Performance,
    )?;
    let mut story = harness.story(&app, RunClass::Performance)?;
    let settled = story.wait_within(
        Duration::from_secs(30),
        shows::workspace(Workspace::Trail)
            & shows::view(View::Browse)
            & shows::library(1)
            & shows::areas(1)
            & shows::basemap_tiles_at_least(1)
            // A fallback draws the same fixture pattern at a different scale.
            & shows::painted(),
    )?;
    let map = settled
        .anchor(&Target::Map.to_string())
        .ok_or_else(|| crate::harness::verdict("map-area story omitted its map target"))?
        .clone();
    let baseline = neutral_capture(&mut story)?;
    let map_region = PixelRegion::anchor(&map);
    let baseline_water = water_ink(&baseline, map_region)?;
    demand(
        baseline_water >= 1_000,
        format!(
            "fixture basemap rendered only {baseline_water} water-like pixels before area mutation"
        ),
    )?;

    let _armed = story
        .click(Target::AddMapArea)?
        .within(instant_budget())
        .until(shows::area_drawing(true) & shows::basemap_tiles_at_least(1))?;
    let selection = selection_geometry(map.rect)?;
    let press = story
        .session()
        .button_down(selection.from.0, selection.from.1, Button::Primary)?;
    let _pressed = story
        .reaction(press)
        .within(instant_budget())
        .next_frame()?;
    let _previewed = story
        .motion_to(selection.to, Motion::default())?
        .within(instant_budget())
        .until(shows::area_drawing(true))?;
    let _preview = story.session().wait_changed_region(
        &baseline,
        selection.region,
        0.003,
        4,
        Duration::from_secs(2),
    )?;
    let release = story.session().button_up(Button::Primary)?;
    let added = story
        .reaction(release)
        .within(instant_budget())
        .until(
            shows::areas(2)
                & shows::area_drawing(false)
                & shows::corpus(CorpusPhase::Updating)
                & shows::basemap_tiles_at_least(1),
        )?
        .into_value();
    demand(
        added.state.saved_trails == 1,
        "adding a map area unloaded the saved trail Library",
    )?;
    assert_basemap_frame(
        &story.capture()?,
        map_region,
        baseline_water,
        "adding a map area",
    )?;
    let _ready = await_corpus_retaining_basemap(&mut story, 2)?;
    assert_basemap_retained(&mut story, baseline_water, "installing the added map area")?;

    rename_and_resize_second_area(&mut story, harness, baseline_water)?;

    exercise_refresh(&mut story)?;
    if let Some(artifacts) = harness.artifacts {
        story
            .capture()?
            .save_png(artifacts.join("story-1-area-lifecycle.png"))?;
    }
    app.terminate()
}

fn rename_and_resize_second_area(
    story: &mut TrailStory<'_, '_>,
    harness: &Harness<'_>,
    baseline_water: usize,
) -> Result<()> {
    let before = region_ledger(harness)?;
    demand(
        before.len() == 2,
        "second map area did not reach durable project configuration",
    )?;
    rename_second_area(story)?;
    demand(
        area_name(harness, &before[1].id)?.as_deref() == Some(AREA_NAME),
        "map-area rename witness advanced before durable configuration",
    )?;
    resize_second_area(story, baseline_water)?;
    let _ready = await_corpus_retaining_basemap(story, 2)?;
    assert_basemap_retained(story, baseline_water, "installing the resized map area")?;
    let after = region_ledger(harness)?;
    demand(
        after.len() == 2 && after[0] == before[0] && after[1] != before[1],
        "corner drag did not replace exactly the selected durable map area",
    )?;
    demand(
        area_name(harness, &after[1].id)?.as_deref() == Some(AREA_NAME),
        "resizing a named map area discarded or mis-keyed its name",
    )
}

fn rename_second_area(story: &mut TrailStory<'_, '_>) -> Result<()> {
    let _opened = story
        .click(Target::AreaRename(1))?
        .within(instant_budget())
        .until(shows::rename(true) & shows::text_focused())?;
    let _typed = story
        .replace_text(Target::AreaRenameField(1), AREA_NAME, shows::text_focused())?
        .next_frame()?;
    let _committed = story
        .key(Key::Return)?
        .within(durable_budget())
        .until(shows::rename(false))?;
    Ok(())
}

fn exercise_refresh(story: &mut TrailStory<'_, '_>) -> Result<()> {
    let browse = story.wait(shows::view(View::Browse) & shows::library(1))?;
    let saved = first_anchor(
        &browse,
        TargetClass::LibraryTrail,
        "saved trail vanished before corpus refresh",
    )?;
    let focused = focus_library_trail(story, &saved)?;
    let baseline = focused
        .state
        .map
        .ok_or_else(|| crate::harness::verdict("saved trail omitted its viewport"))?;
    reveal_inspector_target(story, Target::AddMapArea)?;
    let armed = story
        .click(Target::AddMapArea)?
        .until(shows::view(View::Browse))?
        .into_value();
    let actual = armed
        .state
        .map
        .ok_or_else(|| crate::harness::verdict("map-area tool omitted its viewport"))?;
    demand(
        near_map(actual.center, baseline.center)
            && (actual.world_points - baseline.world_points).abs() <= 1.0e-6,
        format!("arming Add Map Area moved the viewport from {baseline:?} to {actual:?}"),
    )?;
    let browse = story.key(Key::Escape)?.next_frame()?.into_value();
    let saved = first_anchor(
        &browse,
        TargetClass::LibraryTrail,
        "saved trail vanished after cancelling Add Map Area",
    )?;
    let _focused = focus_library_trail(story, &saved)?;

    reveal_inspector_target(story, Target::RefreshTrails)?;
    let _started = story
        .click(Target::RefreshTrails)?
        .within(instant_budget())
        .until(shows::corpus(CorpusPhase::Updating) & shows::view(View::FocusSaved))?;
    let refreshed = await_corpus_retaining_basemap(story, 2)?;
    demand(
        refreshed.state.view == View::FocusSaved && refreshed.state.saved_trails == 1,
        "refreshing the corpus unloaded or unfocused the saved trail",
    )?;
    let actual = refreshed
        .state
        .map
        .ok_or_else(|| crate::harness::verdict("refreshed trail omitted its viewport"))?;
    demand(
        near_map(actual.center, baseline.center)
            && (actual.world_points - baseline.world_points).abs() <= 1.0e-6,
        format!("refreshing trails moved the viewport from {baseline:?} to {actual:?}"),
    )
}

fn resize_second_area(story: &mut TrailStory<'_, '_>, baseline_water: usize) -> Result<()> {
    let target = Target::AreaHandle {
        slot: 1,
        corner: AreaCorner::Southeast,
    };
    let handle = story.anchor(target)?.center();
    let map = story.anchor(Target::Map)?;
    let [x0, y0, x1, y1] = map.rect;
    let map_region = PixelRegion::anchor(&map);
    let destination = screen_point([
        f64::from((f32::from(handle.0) + 44.0).min(x1 - 18.0).max(x0 + 18.0)),
        f64::from((f32::from(handle.1) + 34.0).min(y1 - 18.0).max(y0 + 18.0)),
    ])?;
    demand(
        destination != handle,
        "fixture viewport left no room to resize the second map area",
    )?;
    let baseline = neutral_capture(story)?;
    let mutation = PixelRegion::new(
        i32::from(handle.0.min(destination.0)) - 18,
        i32::from(handle.1.min(destination.1)) - 18,
        i32::from(handle.0.max(destination.0)) + 18,
        i32::from(handle.1.max(destination.1)) + 18,
    );

    let press = story
        .session()
        .button_down(handle.0, handle.1, Button::Primary)?;
    let _captured = story
        .reaction(press)
        .within(instant_budget())
        .until(shows::area_resizing(Some((1, AreaCorner::Southeast))))?;
    let previewed = story
        .motion_to(destination, Motion::default())?
        .within(instant_budget())
        .until(shows::area_resizing(Some((1, AreaCorner::Southeast))))?;
    let grip = previewed
        .into_value()
        .anchor(&target.to_string())
        .ok_or_else(|| crate::harness::verdict("the dragged map corner disappeared"))?
        .center();
    demand(
        grip.0.abs_diff(destination.0) <= 1 && grip.1.abs_diff(destination.1) <= 1,
        "the resized map corner did not follow the pointer",
    )?;
    // Submission and X11 capture are different fences. Keep holding the grip
    // until the preview is visible; the presentation budget above is unchanged.
    let _preview = story.session().wait_changed_region(
        &baseline,
        mutation,
        0.003,
        4,
        Duration::from_secs(2),
    )?;
    let release = story.session().button_up(Button::Primary)?;
    let _committed = story.reaction(release).within(instant_budget()).until(
        shows::area_resizing(None)
            & shows::areas(2)
            & shows::corpus(CorpusPhase::Updating)
            & shows::basemap_tiles_at_least(1),
    )?;
    assert_basemap_frame(
        &story.capture()?,
        map_region,
        baseline_water,
        "resizing a map area",
    )
}

struct Selection {
    from: (i16, i16),
    to: (i16, i16),
    region: PixelRegion,
}

fn selection_geometry(rect: [f32; 4]) -> Result<Selection> {
    let [x0, y0, x1, y1] = rect;
    let center = (f32::midpoint(x0, x1), f32::midpoint(y0, y1));
    let from = screen_point([f64::from(center.0 - 64.0), f64::from(center.1 - 48.0)])?;
    let to = screen_point([f64::from(center.0 + 64.0), f64::from(center.1 + 48.0)])?;
    let region = PixelRegion::new(
        i32::from(from.0) - 8,
        i32::from(from.1) - 8,
        i32::from(to.0) + 8,
        i32::from(to.1) + 8,
    );
    Ok(Selection { from, to, region })
}

fn assert_basemap_retained(
    story: &mut TrailStory<'_, '_>,
    baseline_water: usize,
    operation: &str,
) -> Result<()> {
    let map = story.anchor(Target::Map)?;
    let frame = neutral_capture(story)?;
    assert_basemap_frame(&frame, PixelRegion::anchor(&map), baseline_water, operation)
}

fn assert_basemap_frame(
    frame: &Frame,
    region: PixelRegion,
    baseline_water: usize,
    operation: &str,
) -> Result<()> {
    let actual = water_ink(frame, region)?;
    demand(
        actual.saturating_mul(4) >= baseline_water.saturating_mul(3),
        format!(
            "{operation} blanked the fixture basemap: {actual} water-like pixels remain from {baseline_water}"
        ),
    )
}

fn await_corpus_retaining_basemap(
    story: &mut TrailStory<'_, '_>,
    regions: usize,
) -> Result<crate::harness::TrailFrame> {
    let terminal = story.wait_within(
        Duration::from_secs(30),
        shows::condition("corpus completion or a blank basemap", |state| {
            state.map.as_ref().is_some_and(|map| map.basemap_tiles == 0)
                || state
                    .search
                    .as_ref()
                    .is_some_and(|search| search.corpus == CorpusPhase::Idle)
        }),
    )?;
    let basemap_tiles = terminal
        .state
        .map
        .as_ref()
        .map_or(0, |map| map.basemap_tiles);
    demand(
        basemap_tiles > 0,
        "the basemap lost every presented tile during corpus replacement",
    )?;
    demand(
        terminal
            .state
            .search
            .as_ref()
            .is_some_and(|search| search.corpus == CorpusPhase::Idle)
            && terminal
                .state
                .areas
                .as_ref()
                .is_some_and(|areas| areas.regions == regions)
            && terminal.state.saved_trails == 1,
        "corpus replacement reached an invalid terminal workbench state",
    )?;
    Ok(terminal)
}

fn neutral_capture(story: &mut TrailStory<'_, '_>) -> Result<Frame> {
    let motion = story.session().move_to(4, 4)?;
    let _neutral = story.reaction(motion).next_frame()?;
    story.capture()
}

fn water_ink(frame: &Frame, region: PixelRegion) -> Result<usize> {
    let crop = frame.crop(region)?;
    Ok(crop
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| {
            i16::from(pixel[2]) - i16::from(pixel[0]) >= 28
                && i16::from(pixel[1]) - i16::from(pixel[0]) >= 12
        })
        .count())
}

#[derive(Clone, Debug, PartialEq)]
struct RegionReceipt {
    id: String,
    bounds: [f64; 4],
}

fn region_ledger(harness: &Harness<'_>) -> Result<Vec<RegionReceipt>> {
    let config = harness
        .testbed
        .read_private_to_string("discover-loop/trailgen.toml")?
        .parse::<toml::Table>()
        .map_err(|error| crate::harness::verdict(format!("parse project config: {error}")))?;
    config
        .get("trail_data")
        .and_then(toml::Value::as_table)
        .and_then(|trail_data| trail_data.get("regions"))
        .and_then(toml::Value::as_array)
        .ok_or_else(|| crate::harness::verdict("project config omitted trail-data regions"))?
        .iter()
        .map(|region| {
            let table = region.as_table().ok_or_else(|| {
                crate::harness::verdict("project config carried a non-table region")
            })?;
            let id = table
                .get("id")
                .and_then(toml::Value::as_str)
                .ok_or_else(|| crate::harness::verdict("project region omitted its identity"))?
                .to_owned();
            let bounds = table
                .get("bounds")
                .and_then(toml::Value::as_table)
                .ok_or_else(|| crate::harness::verdict("project region omitted its bounds"))?;
            let coordinate = |name| {
                bounds
                    .get(name)
                    .and_then(toml::Value::as_float)
                    .ok_or_else(|| {
                        crate::harness::verdict(format!(
                            "project region omitted floating-point `{name}`"
                        ))
                    })
            };
            Ok(RegionReceipt {
                id,
                bounds: [
                    coordinate("west")?,
                    coordinate("south")?,
                    coordinate("east")?,
                    coordinate("north")?,
                ],
            })
        })
        .collect()
}

fn area_name(harness: &Harness<'_>, id: &str) -> Result<Option<String>> {
    let config = harness
        .testbed
        .read_private_to_string("discover-loop/trailgen.toml")?
        .parse::<toml::Table>()
        .map_err(|error| crate::harness::verdict(format!("parse project config: {error}")))?;
    Ok(config
        .get("trail_data")
        .and_then(toml::Value::as_table)
        .and_then(|trail_data| trail_data.get("region_names"))
        .and_then(toml::Value::as_table)
        .and_then(|names| names.get(id))
        .and_then(toml::Value::as_str)
        .map(str::to_owned))
}

fn near_map(left: [f64; 2], right: [f64; 2]) -> bool {
    (left[0] - right[0]).abs() <= 1.0e-12 && (left[1] - right[1]).abs() <= 1.0e-12
}

fn acquire_region(story: &mut TrailStory<'_, '_>) -> Result<()> {
    let _drawing = story
        .click(Target::SurveyAddArea)?
        .until(shows::survey_drawing() & shows::basemap_tiles_at_least(1))?;
    let [x0, y0, x1, y1] = story.anchor(Target::SurveyMap)?.rect;
    let center = (f32::midpoint(x0, x1), f32::midpoint(y0, y1));
    let from = screen_point([f64::from(center.0 - 8.0), f64::from(center.1 - 8.0)])?;
    let to = screen_point([f64::from(center.0 + 8.0), f64::from(center.1 + 8.0)])?;
    let press = story
        .session()
        .button_down(from.0, from.1, Button::Primary)?;
    let _acquired = story.reaction(press).next_frame()?;
    let _previewed = story.motion_to(to, Motion::default())?.next_frame()?;
    let release = story.session().button_up(Button::Primary)?;
    let _started = story.reaction(release).until(shows::survey_acquiring(1))?;
    let promoted = story.wait_within(
        Duration::from_secs(30),
        shows::condition("trail workspace or a blank basemap", |state| {
            state.workspace == Workspace::Trail
                || state.map.as_ref().is_some_and(|map| map.basemap_tiles == 0)
        }),
    )?;
    demand(
        promoted.state.workspace == Workspace::Trail
            && promoted
                .state
                .map
                .as_ref()
                .is_some_and(|map| map.basemap_tiles > 0),
        "the first trail-data installation discarded the survey basemap",
    )
}

fn find_and_keep(story: &mut TrailStory<'_, '_>) -> Result<()> {
    let _dormant = story.wait(shows::results_open(false))?;
    configure_search(story)?;
    let mut strike = story.key(Key::Return)?;
    let _progress =
        strike.until(shows::search(SearchPhase::Running) & shows::results_open(true))?;
    let _eager = strike.until(shows::candidates_at_least(1))?;
    drop(strike);

    let complete = story.wait_within(
        Duration::from_secs(20),
        shows::candidates_at_least(1) & shows::search(SearchPhase::Idle),
    )?;
    let candidate = first_anchor(
        &complete,
        TargetClass::Candidate,
        "search produced no visible result tile",
    )?;
    let _focused = story
        .click_anchor(&candidate)?
        .until(shows::view(View::FocusCandidate))?;
    reveal_inspector_target(story, Target::FocusSave)?;
    let _saved = story
        .click(Target::FocusSave)?
        .until(shows::view(View::FocusSaved) & shows::library(1))?;
    Ok(())
}

fn configure_search(story: &mut TrailStory<'_, '_>) -> Result<()> {
    exercise_calibration(story)?;
    let frame = story.wait(shows::map())?;
    let initial_scale = frame
        .state
        .map
        .as_ref()
        .map(|map| map.world_points)
        .unwrap_or_default();
    let center = story.anchor(Target::Map)?.center();
    let _zoom = story
        .wheel(
            center,
            -14,
            Wheel {
                tick_duration: Duration::from_millis(24),
            },
        )?
        .until(shows::map_scale_at_least(
            800_000.0_f64.max(initial_scale * 128.0),
        ))?;
    let _settled = story.wait_stable(
        Duration::from_secs(8),
        Duration::from_millis(160),
        "trailhead-placement viewport to settle",
        |frame| {
            frame.state.map.as_ref().map(|map| {
                [
                    map.center[0].to_bits(),
                    map.center[1].to_bits(),
                    map.world_points.to_bits(),
                ]
            })
        },
    )?;
    let frame = story.wait(shows::parking_marks_at_least(1))?;
    exercise_color_legend(story, &frame)?;
    let frame = story.wait(shows::coloring(TrailColoring::Terrain))?;
    let trailhead_coord = [-98.5, 39.5];
    let trailhead = map_pixel(&frame, trailhead_coord)?;
    let unprobed = story.capture()?;
    let _probed = story
        .modified_click_at(trailhead, Button::Primary, Modifiers::ALT)?
        .until(shows::map_probe(trailhead_coord, 0.001))?;
    let probe_plate = PixelRegion::anchor(&story.anchor(Target::MapProbe)?);
    let probed = story.session().wait_changed_region(
        &unprobed,
        probe_plate,
        0.01,
        2,
        Duration::from_secs(4),
    )?;
    demand(
        unprobed.difference_region(&probed, probe_plate, 2)? >= 0.01,
        "Alt-click reported a coordinate probe without painting its map marker",
    )?;
    reveal_inspector_target(story, Target::TrailheadPlacement)?;
    let _armed = story.click(Target::TrailheadPlacement)?.next_frame()?;
    let _placed = story
        .click_at(trailhead, Button::Primary)?
        .until(shows::trailhead())?;
    // Trailhead placement settles after inspector layout; fence its reflow before targeting it again.
    let reflow = story.session().move_to(4, 4)?;
    let reflowed = story.reaction(reflow).next_frame()?;
    demand(
        reflowed
            .value()
            .anchor(&Target::TrailheadPin.to_string())
            .is_some(),
        "Finder retained the trailhead without painting its map pin",
    )?;
    reveal_inspector_target(story, Target::Boundary)?;
    let _armed = story
        .click(Target::Boundary)?
        .until(shows::boundary_drawing(true))?;

    let _bounded = lasso_boundary(story, 0.15)?;
    reveal_inspector_target(story, Target::MovingTimeMin)?;
    let _time_min = story
        .replace_text(Target::MovingTimeMin, "0.5", shows::text_focused())?
        .next_frame()?;
    reveal_inspector_target(story, Target::MovingTimeMax)?;
    let _time_max = story
        .replace_text(Target::MovingTimeMax, "4.0", shows::text_focused())?
        .next_frame()?;
    reveal_inspector_target(story, Target::LowerLimbLoad)?;
    let _load = story
        .replace_text(Target::LowerLimbLoad, "8.0", shows::text_focused())?
        .next_frame()?;
    Ok(())
}

fn exercise_calibration(story: &mut TrailStory<'_, '_>) -> Result<()> {
    let _opened = story.key(Key::Function(2))?.until(shows::settings(true))?;
    // egui centers a newly opened window once its first measured size is known. Force that
    // reflow before resolving a coordinate from the settings witness.
    let repaint = story.session().move_to(4, 4)?;
    let _reflowed = story.reaction(repaint).next_frame()?;
    let target = "eternalist.settings.entry/base_pace_kmh";
    let settled = story.wait_stable(
        Duration::from_secs(3),
        Duration::from_millis(160),
        "Settings Base Pace control to settle",
        |frame| {
            frame
                .anchor(target)
                .map(|anchor| anchor.rect.map(f32::to_bits))
        },
    )?;
    let control = settled
        .anchor(target)
        .ok_or_else(|| crate::harness::verdict("Settings omitted its Base Pace control"))?;
    let wheel = screen_point([
        f64::from(control.rect[2]) - 16.0,
        f64::from(control.center().1),
    ])?;
    let _aimed = story.motion_to(wheel, Motion::default())?.next_frame()?;
    // An unrelated repaint is not a receipt for a keyboard detent.
    for tenth in 51..=62 {
        let _focused = story.click_current(Button::Primary)?.next_frame()?;
        let _step = story
            .key(Key::Up)?
            .until(shows::base_pace(f64::from(tenth) / 10.0))?;
    }
    let scale = story.anchor("eternalist.settings.entry/font_scale")?;
    let extra_large = screen_point([f64::from(scale.rect[2]) - 5.0, f64::from(scale.center().1)])?;
    let _aimed = story
        .motion_to(extra_large, Motion::default())?
        .next_frame()?;
    let _scaled = story.click_current(Button::Primary)?.next_frame()?;
    let _closed = story
        .chord(Modifiers::CTRL, Key::Character(','))?
        .until(shows::settings(false) & shows::configuration_settled())?;

    reveal_inspector_target(story, Target::BasePace)?;
    let baseline = neutral_capture(story)?;
    let pace = story.anchor(Target::BasePace)?.center();
    let _hovered = story.motion_to(pace, Motion::default())?.next_frame()?;
    let card = story.anchor(Target::GlossCard)?;
    let region = PixelRegion::anchor(&card);
    let visible =
        story
            .session()
            .wait_changed_region(&baseline, region, 0.02, 2, Duration::from_secs(4))?;
    demand(
        baseline.difference_region(&visible, region, 2)? >= 0.02,
        "Base Pace exposed a semantic gloss without presenting it",
    )
}

fn verify_configuration(harness: &Harness<'_>) -> Result<()> {
    let configuration = harness
        .testbed
        .read_private_to_string("xdg/config/trailgen/preferences.toml")?
        .parse::<toml::Table>()
        .map_err(|error| crate::harness::verdict(format!("parse configuration: {error}")))?;
    demand(
        configuration
            .get("base_pace_kmh")
            .and_then(toml::Value::as_float)
            == Some(BASE_PACE_KMH),
        "Base Pace did not reach XDG configuration",
    )?;
    demand(
        configuration
            .get("font_scale")
            .and_then(toml::Value::as_str)
            == Some("extra_large"),
        "Extra Large font scale did not reach XDG configuration",
    )
}

fn exercise_color_legend(
    story: &mut TrailStory<'_, '_>,
    frame: &crate::harness::TrailFrame,
) -> Result<()> {
    let northwest = map_pixel(frame, [-98.516, 39.516])?;
    let southeast = map_pixel(frame, [-98.484, 39.484])?;
    let region = PixelRegion::new(
        i32::from(northwest.0.min(southeast.0)) - 12,
        i32::from(northwest.1.min(southeast.1)) - 12,
        i32::from(northwest.0.max(southeast.0)) + 12,
        i32::from(northwest.1.max(southeast.1)) + 12,
    );
    let class = story.capture()?;
    assert_solid_tube_is_coreless(&class, frame)?;
    let _formal_state = story
        .click(Target::LegendFormality)?
        .until(shows::coloring(TrailColoring::Formality))?;
    let formal =
        story
            .session()
            .wait_changed_region(&class, region, 0.002, 5, Duration::from_secs(4))?;
    let formal_difference = class.difference_region(&formal, region, 5)?;
    demand(
        formal_difference >= 0.000_5,
        "formality selector changed semantic state without recoloring map trails",
    )?;
    let _terrain_state = story
        .click(Target::LegendTerrain)?
        .until(shows::coloring(TrailColoring::Terrain))?;
    let terrain =
        story
            .session()
            .wait_changed_region(&formal, region, 0.002, 5, Duration::from_secs(4))?;
    let terrain_difference = formal.difference_region(&terrain, region, 5)?;
    demand(
        terrain_difference >= 0.000_5,
        "terrain selector changed semantic state without recoloring map trails",
    )?;
    Ok(())
}

fn assert_solid_tube_is_coreless(
    frame: &Frame,
    witness: &crate::harness::TrailFrame,
) -> Result<()> {
    let left = map_pixel(witness, [-98.508, 39.486])?;
    let right = map_pixel(witness, [-98.492, 39.486])?;
    let y = i32::midpoint(i32::from(left.1), i32::from(right.1));
    let region = PixelRegion::new(
        i32::from(left.0.min(right.0)),
        y - 4,
        i32::from(left.0.max(right.0)) + 1,
        y + 5,
    );
    let crop = frame.crop(region)?;
    let pixels = crop.rgba().as_chunks::<4>().0.iter();
    let colored = pixels
        .clone()
        .filter(|pixel| {
            pixel[0].saturating_sub(pixel[2]) >= 40 && pixel[1].saturating_sub(pixel[2]) >= 20
        })
        .count();
    let dark = pixels
        .filter(|pixel| pixel[0] <= 115 && pixel[1] <= 115 && pixel[2] <= 115)
        .count();
    demand(
        colored >= 48,
        "solid-core oracle could not find the fixture's easy / gravel tube",
    )?;
    demand(
        dark <= 8,
        format!("easy / gravel tube retained {dark} near-black core pixels"),
    )
}

fn verify_discovery(harness: &Harness<'_>) -> Result<()> {
    let config = harness
        .testbed
        .read_private_to_string("discover-loop/trailgen.toml")?
        .parse::<toml::Table>()
        .map_err(|error| crate::harness::verdict(format!("parse project config: {error}")))?;
    demand(
        config
            .get("trail_data")
            .and_then(toml::Value::as_table)
            .and_then(|trail_data| trail_data.get("managed"))
            .and_then(toml::Value::as_bool)
            == Some(true),
        "discovered project is not managed",
    )?;
    let index = read_json(harness.testbed, "discover-loop/cache/trails.json")?;
    demand(
        index["summary"]["edges"]
            .as_u64()
            .is_some_and(|edges| edges > 0),
        "provider acquisition committed an empty graph",
    )?;
    demand(
        index["summary"]["inventory"]["parking_places"].as_u64() == Some(1),
        "provider acquisition did not retain the unnamed public parking place",
    )?;
    let parking = read_json(harness.testbed, "discover-loop/cache/parking.json")?;
    demand(
        parking["places"]
            .as_array()
            .is_some_and(|places| places.len() == 1),
        "parking index did not commit the acquired public place",
    )?;
    let providers = index["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|receipt| receipt["provider"].as_str())
        .collect::<BTreeSet<_>>();
    demand(
        providers.contains("osm") && providers.contains("usgs-national-trails"),
        "discovered project omitted a trail-provider receipt family",
    )?;
    for raw in index["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|receipt| receipt["raw_path"].as_str())
    {
        let _receipt = harness
            .testbed
            .read_private(Path::new("discover-loop").join(raw))?;
    }
    demand(
        index["elevation"]
            .as_array()
            .is_some_and(|receipts| !receipts.is_empty()),
        "discovered project omitted terrain receipts",
    )?;
    let library = read_json(harness.testbed, "discover-loop/library/index.json")?;
    demand(
        library["trails"]
            .as_array()
            .is_some_and(|trails| trails.len() == 1),
        "saved discovery did not reach the durable Library",
    )?;
    demand(
        library["search"]["moving_time_s"]["min"].as_f64() == Some(0.5 * 3_600.0)
            && library["search"]["moving_time_s"]["max"].as_f64() == Some(4.0 * 3_600.0),
        "moving-time search window did not survive into the durable recipe",
    )?;
    demand(
        library["search"]["lower_limb_load_km"].as_f64() == Some(8.0),
        "lower-limb-load target did not survive into the durable recipe",
    )
}
