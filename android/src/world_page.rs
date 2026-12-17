//! Slint mapping for the World clock page. All maths lives in `world_dial`.

use slint::{Color, ModelRc, SharedString, VecModel};

use crate::GlanceApp;
use crate::ui::WorldCityLabel;
use crate::world_dial::{DialRender, Rgb};

fn color(rgb: Rgb) -> Color {
    Color::from_rgb_u8(rgb.r, rgb.g, rgb.b)
}

/// Applies every World clock contract value to the Slint component.
pub fn apply_to_ui(ui: &GlanceApp, render: &DialRender) {
    ui.set_world_disc_cx(render.disc_cx);
    ui.set_world_disc_cy(render.disc_cy);
    ui.set_world_disc_r(render.disc_r);
    ui.set_world_disc_glass(render.disc_glass);
    ui.set_world_marks_quarter(SharedString::from(render.marks_quarter.as_str()));
    ui.set_world_marks_hour(SharedString::from(render.marks_hour.as_str()));
    ui.set_world_city_lines(SharedString::from(render.city_lines.as_str()));
    ui.set_world_pointer(SharedString::from(render.pointer.as_str()));

    let labels: Vec<WorldCityLabel> = render
        .labels
        .iter()
        .map(|label| WorldCityLabel {
            code: SharedString::from(label.code.as_str()),
            time: SharedString::from(label.time.as_str()),
            x: label.x,
            y: label.y,
            angle: label.angle,
            opacity: label.opacity,
            selected: label.selected,
        })
        .collect();
    ui.set_world_cities(ModelRc::new(VecModel::from(labels)));

    ui.set_world_readout(SharedString::from(render.readout.as_str()));
    ui.set_world_readout_x(render.readout_x);
    ui.set_world_readout_y(render.readout_y);
    ui.set_world_readout_ink(color(render.readout_ink));
    ui.set_world_readout_away(render.readout_away);

    ui.set_world_hh(SharedString::from(render.hh.as_str()));
    ui.set_world_mm(SharedString::from(render.mm.as_str()));
    ui.set_world_ampm(SharedString::from(render.am_pm.as_str()));
    ui.set_world_weekday(SharedString::from(render.weekday.as_str()));
    ui.set_world_date(SharedString::from(render.date.as_str()));
    ui.set_world_weather_line(SharedString::from(render.weather_line.as_str()));
    ui.set_world_mood(SharedString::from(render.mood.as_str()));
    ui.set_world_diff(SharedString::from(render.diff.as_str()));
    ui.set_world_city(SharedString::from(render.city.as_str()));
    ui.set_world_ink(color(render.ink));
    ui.set_world_red(color(render.red));
    ui.set_world_sky(color(render.sky));
    ui.set_world_phase(SharedString::from(render.phase.as_str()));
    ui.set_world_scene(SharedString::from(render.scene.as_str()));
    ui.set_world_scene_accent(color(render.scene_accent));
}
