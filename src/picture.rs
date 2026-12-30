//! Pictures of the real session, each one allowed by the user, and making pictures small.

use std::io::Cursor;
use std::process::Command;
use std::time::Duration;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{GenericImageView, RgbImage};

use crate::{control, jff, refuse, run, wayland, Refused, Result};

const DOTS: f64 = 800.0 * 450.0;
const ASK: Duration = Duration::from_secs(45);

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

/// The size a picture is sent in: small text can still be read, and it costs an AI little.
fn small(width: u32, height: u32) -> (u32, u32) {
    let scale = (DOTS / (width as f64 * height as f64)).sqrt().min(1.0);
    let part = |side: u32| ((side as f64 * scale).round() as u32).max(1);
    (part(width), part(height))
}

/// `area` is x, y, width and height in the small picture, that part is sent as sharp as fits.
pub fn shrink(picture: &RgbImage, area: Option<[u32; 4]>, full: bool) -> Result<Vec<u8>> {
    let (width, height) = picture.dimensions();
    let mut part = picture.view(0, 0, width, height);
    if let Some([x, y, w, h]) = area {
        let (small_width, small_height) = small(width, height);
        if w == 0 || h == 0 || x >= small_width || y >= small_height {
            refuse!("the area is not in the picture, that is {small_width}x{small_height}");
        }
        let scale = width as f64 / small_width as f64;
        let big = |side: u32| (side as f64 * scale) as u32;
        let (x, y) = (big(x).min(width - 1), big(y).min(height - 1));
        let (w, h) = (big(w).clamp(1, width - x), big(h).clamp(1, height - y));
        part = picture.view(x, y, w, h);
    }
    let (width, height) = part.dimensions();
    let size = small(width, height);
    let picture = if full || size == (width, height) {
        part.to_image()
    } else {
        imageops::resize(&*part, size.0, size.1, FilterType::CatmullRom)
    };
    let mut out = Cursor::new(Vec::new());
    let quality = if full { 85 } else { 60 };
    picture
        .write_with_encoder(JpegEncoder::new_with_quality(&mut out, quality))
        .map_err(|err| Refused(format!("the picture could not be written: {err}")))?;
    Ok(out.into_inner())
}

pub fn read(png: &[u8]) -> Result<RgbImage> {
    match image::load_from_memory(png) {
        Ok(picture) => Ok(picture.to_rgb8()),
        Err(err) => refuse!("the picture could not be read: {err}"),
    }
}

pub fn screenshot(window: Option<u64>, monitor: Option<&str>) -> Result<RgbImage> {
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
            format!("The whole monitor {monitor}")
        }
        _ => refuse!("name a window or a monitor, one of them"),
    };
    let asks = !control::is_on();
    // notifications can have markup
    if asks && !allowed(&what.replace('<', "").replace('&', "+"))? {
        refuse!("the user did not allow this screenshot");
    }
    if let Some(id) = window {
        let reply = jff::ask(&socket, &format!("window-thumbnail {id} 1600 1200 own"))?;
        return read(&std::fs::read(reply["path"].as_str().unwrap_or_default())?);
    }
    // the notification goes first
    if asks {
        std::thread::sleep(Duration::from_millis(600));
    }
    wayland::picture(&jff::runtime_dir().join(jff::display(&socket)), monitor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_big_picture_gets_small_and_keeps_its_shape() {
        let size = |w, h| {
            let jpeg = shrink(&RgbImage::new(w, h), None, false).unwrap();
            image::load_from_memory(&jpeg).unwrap().to_rgb8().dimensions()
        };
        assert_eq!(size(1920, 1080), (800, 450));
        assert_eq!(size(2560, 1080), (924, 390));
        assert_eq!(size(300, 200), (300, 200));
    }

    #[test]
    fn a_part_is_as_sharp_as_it_was() {
        let red = image::Rgb([220, 10, 10]);
        let picture = RgbImage::from_fn(1920, 1080, |x, y| {
            if x >= 960 && y < 540 {
                red
            } else {
                image::Rgb([0; 3])
            }
        });
        let part = |area| {
            let jpeg = shrink(&picture, Some(area), false)?;
            Ok::<_, Refused>(image::load_from_memory(&jpeg).unwrap().to_rgb8())
        };
        let corner = part([400, 0, 200, 100]).unwrap();
        assert_eq!(corner.dimensions(), (480, 240));
        assert!(corner.get_pixel(5, 235)[0] > 180);
        assert_eq!(part([700, 400, 900, 900]).unwrap().dimensions(), (240, 120));
        assert!(part([800, 0, 10, 10]).is_err() && part([0, 0, 0, 5]).is_err());
    }
}
