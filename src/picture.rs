//! Pictures of the real session, each one allowed by the user, and making pictures small.

use std::io::Cursor;
use std::process::Command;
use std::time::Duration;

use image::{codecs::jpeg::JpegEncoder, imageops::FilterType};

use crate::{jff, refuse, run, Result};

const WIDTH: u32 = 1000;
const ASK: Duration = Duration::from_secs(45);
const WAIT: Duration = Duration::from_secs(15);

/// Asks the user with a notification. Anything but a click on Allow is a no.
fn allowed(what: &str) -> Result<bool> {
    if !run::exists("notify-send") {
        refuse!("notify-send is needed to ask the user for a screenshot");
    }
    let mut ask = Command::new("notify-send");
    ask.args(["-a", "jff", "-u", "critical", "-A", "allow=Allow", "-A", "deny=Deny", "--"]);
    ask.args(["An AI wants a screenshot", what]);
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        let bus = format!("unix:path={}/bus", jff::runtime_dir().display());
        ask.env("DBUS_SESSION_BUS_ADDRESS", bus);
    }
    let Ok(done) = run::run(&mut ask, ASK) else {
        return Ok(false);
    };
    let said = String::from_utf8_lossy(&done.out);
    Ok(done.ok && said.split_whitespace().last() == Some("allow"))
}

/// At most [`WIDTH`] wide, as JPEG. As it is when that does not work out.
pub fn smaller(picture: Vec<u8>) -> Vec<u8> {
    let Ok(mut image) = image::load_from_memory(&picture) else {
        return picture;
    };
    if image.width() > WIDTH {
        image = image.resize(WIDTH, u32::MAX, FilterType::Triangle);
    }
    let mut out = Cursor::new(Vec::new());
    match image.to_rgb8().write_with_encoder(JpegEncoder::new_with_quality(&mut out, 85)) {
        Ok(()) => out.into_inner(),
        Err(_) => picture,
    }
}

fn grim(display: &str, monitor: &str) -> Result<Vec<u8>> {
    let mut grim = Command::new("grim");
    grim.args(["-t", "png", "-l", "1", "-o", monitor, "-"])
        .env("XDG_RUNTIME_DIR", jff::runtime_dir())
        .env("WAYLAND_DISPLAY", display);
    let done = run::run(&mut grim, WAIT)?;
    if !done.ok {
        refuse!("grim failed: {}", done.err);
    }
    Ok(done.out)
}

pub fn screenshot(window: Option<u64>, monitor: Option<&str>) -> Result<Vec<u8>> {
    let socket = jff::find()?;
    let what = match (window, monitor) {
        (Some(id), None) => {
            let info = &jff::ask(&socket, &format!("window-info {id}"))?["window"];
            let app = info["app_id"].as_str().unwrap_or("window");
            format!("{app}: {}", info["title"].as_str().unwrap_or_default())
        }
        (None, Some(monitor)) => {
            let outputs = jff::ask(&socket, "outputs")?;
            let outputs = outputs["outputs"].as_array().into_iter().flatten();
            let names: Vec<_> = outputs.filter_map(|output| output["name"].as_str()).collect();
            if !names.contains(&monitor) {
                refuse!("no monitor {monitor:?}, there are: {}", names.join(", "));
            }
            if !run::exists("grim") {
                refuse!("grim is needed for a picture of a monitor");
            }
            format!("The whole monitor {monitor}")
        }
        _ => refuse!("name a window or a monitor, one of them"),
    };
    // notifications can have markup
    if !allowed(&what.replace('<', "").replace('&', "+"))? {
        refuse!("the user did not allow this screenshot");
    }
    if let Some(id) = window {
        let reply = jff::ask(&socket, &format!("window-thumbnail {id} 1600 1200 own"))?;
        return Ok(std::fs::read(reply["path"].as_str().unwrap_or_default())?);
    }
    // the notification goes first
    std::thread::sleep(Duration::from_millis(600));
    grim(&jff::display(&socket), monitor.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_big_picture_gets_small_and_keeps_its_shape() {
        let mut png = Cursor::new(Vec::new());
        let big = image::RgbaImage::from_pixel(2000, 1000, image::Rgba([200, 10, 10, 255]));
        big.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let out = image::load_from_memory(&smaller(png.into_inner())).unwrap().to_rgb8();
        assert_eq!(out.dimensions(), (1000, 500));
        assert!(out.get_pixel(500, 250)[0] > 180);
        assert_eq!(smaller(b"no picture".to_vec()), b"no picture");
    }
}
