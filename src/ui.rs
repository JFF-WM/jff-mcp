//! What is on the windows of the test jff, as the apps tell it to screen readers (AT-SPI), and using it
//! by name.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use futures_util::future::{join, join3, join_all, BoxFuture};
use serde_json::Value;
use zbus::blocking::connection::Builder;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::{inside, jff, refuse, wayland, Refused, Result};

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const ACTION: &str = "org.a11y.atspi.Action";
const COMPONENT: &str = "org.a11y.atspi.Component";
const EDITABLE: &str = "org.a11y.atspi.EditableText";
const TEXT: &str = "org.a11y.atspi.Text";

const TOO_MANY: usize = 4000;
const LINES: usize = 150;
const WORDS: usize = 120;
const SETTLE: Duration = Duration::from_secs(2);
/// How long an app may take to begin to tell.
const SPEAK: Duration = Duration::from_secs(4);

// bits of the state set
const ACTIVE: u64 = 1 << 1;
const CHECKED: u64 = 1 << 4;
const EDITABLE_STATE: u64 = 1 << 7;
const ENABLED: u64 = 1 << 8;
const EXPANDED: u64 = 1 << 10;
const FOCUSED: u64 = 1 << 12;
const PRESSED: u64 = 1 << 20;
const SELECTED: u64 = 1 << 23;
const SENSITIVE: u64 = 1 << 24;
const SHOWING: u64 = 1 << 25;

/// What can be used, by the number AT-SPI has for it. What is in it only repeats it, but not in all.
fn used(role: u32) -> Option<(&'static str, bool)> {
    Some(match role {
        7 => ("checkbox", false),
        8 => ("menu checkbox", false),
        11 => ("combo box", true),
        26 => ("icon", false),
        32 => ("list item", true),
        33 => ("menu", true),
        35 => ("menu item", false),
        37 => ("tab", true),
        43 => ("button", false),
        44 => ("radio button", false),
        45 => ("menu radio button", false),
        51 => ("slider", false),
        52 => ("spin button", false),
        62 => ("toggle button", false),
        88 => ("link", false),
        91 => ("tree item", true),
        129 => ("menu button", true),
        130 => ("switch", false),
        _ => return None,
    })
}

/// Label, status bar, text, paragraph, heading, static.
const WORDY: [u32; 6] = [29, 54, 61, 73, 83, 116];
/// Password text: it is not read.
const PASSWORD: u32 = 40;
const COMBO_BOX: u32 = 11;
const MENU: u32 = 33;
const DOCUMENTS: [u32; 2] = [82, 95];

type Id = (String, OwnedObjectPath);

#[derive(Clone, PartialEq)]
struct Place {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[derive(Clone, PartialEq)]
struct Element {
    id: Id,
    window: u64,
    role: &'static str,
    name: String,
    value: Option<String>,
    states: u64,
    /// In the window.
    place: Place,
    /// It is in a popup of GTK 4, which does not say where that is.
    adrift: bool,
}

/// A line of the answer: something to use, or only words.
#[derive(Clone, PartialEq)]
enum Line {
    /// And whether it told nothing.
    Window(u64, String, bool),
    Use(Element),
    Words(String),
}

/// Where a walk is.
struct On<'a> {
    window: u64,
    shift: (i32, i32),
    count: &'a AtomicUsize,
    gtk4: bool,
}

/// The apps of one test jff. The numbers of the last [`Ui::look`] stay good until the next one.
pub struct Ui {
    bus: zbus::Connection,
    found: Vec<Element>,
    silent: HashSet<u64>,
}

fn cut(text: &str, most: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

impl Element {
    fn says(&self) -> String {
        let mut out = self.role.to_string();
        if !self.name.is_empty() {
            out += &format!(" {:?}", cut(&self.name, WORDS));
        }
        if let Some(value) = self.value.as_ref().filter(|value| !value.is_empty()) {
            out += &format!(" = {:?}", cut(value, WORDS));
        }
        for (state, word) in [
            (CHECKED, "checked"),
            (PRESSED, "pressed"),
            (SELECTED, "selected"),
            (EXPANDED, "open"),
            (FOCUSED, "focused"),
        ] {
            if self.states & state != 0 {
                out += &format!(", {word}");
            }
        }
        // GTK says one, Qt the other
        if self.states & (ENABLED | SENSITIVE) == 0 {
            out += ", disabled";
        }
        out
    }
}

/// In the sandbox: has the apps tell what is on their windows. Asked over D-Bus, as not every
/// at-spi-bus-launcher has options for it.
pub fn enable() {
    let bus = (0..100).find_map(|_| {
        std::thread::sleep(Duration::from_millis(20));
        Builder::address("unix:path=/run/test/bus").ok()?.build().ok()
    });
    let Some(bus) = bus else { return };
    // the second one is not in all versions
    for name in ["IsEnabled", "ScreenReaderEnabled"] {
        let result = bus.call_method(
            Some("org.a11y.Bus"),
            "/org/a11y/bus",
            Some("org.freedesktop.DBus.Properties"),
            "Set",
            &("org.a11y.Status", name, zbus::zvariant::Value::from(true)),
        );
        if let Err(err) = result {
            eprintln!("{name}: {err}");
        }
    }
}

impl Ui {
    /// `run` is what the sandbox has as /run/test.
    pub fn connect(run: &Path) -> Result<Self> {
        let session = Builder::async_io_unix_stream(inside::connect_to(&run.join("bus"))?)
            .method_timeout(Duration::from_secs(5))
            .build()
            .map_err(|err| {
                Refused(format!("no D-Bus in the test jff, is dbus installed? {err}"))
            })?;
        let address: String = session
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.a11y.Bus"),
                "GetAddress",
                &(),
            )
            .and_then(|reply| reply.body().deserialize())
            .map_err(|err| {
                Refused(format!("apps cannot be read, at-spi2-core is missing or fails: {err}"))
            })?;
        // whoever answered may be anything, so only a socket in there will do
        let path = address.split(',').next().and_then(|a| a.strip_prefix("unix:path=/run/test/"));
        let Some(path) = path else {
            refuse!("apps cannot be read, their bus is at {address:?}");
        };
        let bus = Builder::async_io_unix_stream(inside::connect(run, path.as_ref())?)
            // an app that hangs must not hang this
            .method_timeout(Duration::from_millis(1500))
            .build()?
            .into_inner();
        Ok(Self { bus, found: Vec::new(), silent: HashSet::new() })
    }

    async fn call<A, R>(&self, id: &Id, interface: &str, method: &str, args: &A) -> Result<R>
    where
        A: serde::Serialize + zbus::zvariant::DynamicType + Sync,
        R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    {
        let to = Some(id.0.as_str());
        let reply = self.bus.call_method(to, &id.1, Some(interface), method, args).await?;
        Ok(reply.body().deserialize()?)
    }

    async fn property<T: TryFrom<OwnedValue>>(
        &self,
        id: &Id,
        interface: &str,
        name: &str,
    ) -> Option<T> {
        const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
        let value = self.call::<_, OwnedValue>(id, PROPERTIES, "Get", &(interface, name)).await;
        value.ok()?.try_into().ok()
    }

    async fn name(&self, id: &Id) -> String {
        self.property(id, ACCESSIBLE, "Name").await.unwrap_or_default()
    }

    async fn children(&self, id: &Id) -> Vec<Id> {
        self.call(id, ACCESSIBLE, "GetChildren", &()).await.unwrap_or_default()
    }

    async fn states(&self, id: &Id) -> u64 {
        let words: Vec<u32> = self.call(id, ACCESSIBLE, "GetState", &()).await.unwrap_or_default();
        words.iter().take(2).rev().fold(0, |all, word| all << 32 | u64::from(*word))
    }

    async fn place(&self, id: &Id) -> Option<Place> {
        const IN_WINDOW: u32 = 1;
        let place = self.call::<_, (i32, i32, i32, i32)>(id, COMPONENT, "GetExtents", &IN_WINDOW);
        let (x, y, width, height) = place.await.ok()?;
        (width > 0 && height > 0).then_some(Place { x, y, width, height })
    }

    async fn text(&self, id: &Id) -> Option<String> {
        // GTK 4 does not take -1 for the end
        let count: i32 = self.property(id, TEXT, "CharacterCount").await?;
        self.call(id, TEXT, "GetText", &(0, count)).await.ok()
    }

    /// For what has no name of its own: what names it for the user.
    async fn other_name(&self, id: &Id) -> String {
        const LABELLED_BY: u32 = 2;
        let relations: Vec<(u32, Vec<Id>)> =
            self.call(id, ACCESSIBLE, "GetRelationSet", &()).await.unwrap_or_default();
        let labels = relations.iter().filter(|relation| relation.0 == LABELLED_BY);
        for label in labels.flat_map(|relation| &relation.1) {
            let name = self.name(label).await;
            if !name.is_empty() {
                return name;
            }
        }
        let attributes: HashMap<String, String> =
            self.call(id, ACCESSIBLE, "GetAttributes", &()).await.unwrap_or_default();
        if let Some(hint) =
            ["placeholder-text", "placeholder"].iter().find_map(|a| attributes.get(*a))
        {
            return hint.clone();
        }
        self.property(id, ACCESSIBLE, "Description").await.unwrap_or_default()
    }

    /// The names of what is in it, for a button that only has a label in it.
    fn inside<'a>(&'a self, id: &'a Id, deep: usize) -> BoxFuture<'a, String> {
        Box::pin(async move {
            let mut names = Vec::new();
            for child in self.children(id).await.iter().take(8) {
                let mut name = self.name(child).await;
                if name.is_empty() && deep > 0 {
                    name = self.inside(child, deep - 1).await;
                }
                names.extend((!name.is_empty() && !names.contains(&name)).then_some(name));
            }
            names.join(" ")
        })
    }

    async fn element(
        &self,
        id: &Id,
        role: u32,
        states: u64,
        adrift: bool,
        on: &On<'_>,
    ) -> Option<Element> {
        let field = states & EDITABLE_STATE != 0;
        let mut place = self.place(id).await?;
        place.x += on.shift.0;
        place.y += on.shift.1;
        let mut name = self.name(id).await;
        if name.is_empty() {
            name = self.other_name(id).await;
        }
        if name.is_empty() && !field {
            name = self.inside(id, 2).await;
        }
        let value = match role {
            PASSWORD => Some(String::new()),
            _ if field => Some(self.text(id).await.unwrap_or_default()),
            _ => None,
        };
        let role = match role {
            PASSWORD => "password field",
            _ => used(role).map_or("field", |used| used.0),
        };
        Some(Element {
            id: id.clone(),
            window: on.window,
            role,
            name,
            value,
            states,
            place,
            adrift,
        })
    }

    fn walk<'a>(&'a self, id: &'a Id, popup: bool, on: &'a On<'a>) -> BoxFuture<'a, Vec<Line>> {
        Box::pin(async move {
            if on.count.fetch_add(1, Ordering::Relaxed) > TOO_MANY {
                return Vec::new();
            }
            let role = self.call::<_, u32>(id, ACCESSIBLE, "GetRole", &());
            let (states, role, children) = join3(self.states(id), role, self.children(id)).await;
            if states & SHOWING == 0 {
                return Vec::new();
            }
            let role = role.unwrap_or(0);
            let field = states & EDITABLE_STATE != 0 && !DOCUMENTS.contains(&role);
            let mut out = Vec::new();
            let mut deeper = true;
            if field || used(role).is_some() {
                out.extend(self.element(id, role, states, popup, on).await.map(Line::Use));
                // GTK 4 has a button of the same name in a combo box
                let open = states & EXPANDED != 0;
                let inside = used(role).is_some_and(|used| used.1) && role != COMBO_BOX;
                deeper = !field && (open || inside);
            } else if WORDY.contains(&role) {
                let mut words = self.name(id).await;
                if words.is_empty() {
                    // a sign stands for what is in it
                    words = self.text(id).await.unwrap_or_default().replace('\u{fffc}', "");
                }
                let words = cut(&words, WORDS);
                out.extend((!words.is_empty()).then_some(Line::Words(words)));
            }
            if deeper {
                let popup = popup || on.gtk4 && (states & EXPANDED != 0 || role == MENU);
                let inside =
                    join_all(children.iter().map(|child| self.walk(child, popup, on))).await;
                out.extend(inside.into_iter().flatten());
            }
            out
        })
    }

    /// The window that a frame of an app is.
    async fn window<'w>(&self, frame: &Id, own: &[&'w Value]) -> Option<&'w Value> {
        if let [window] = own {
            return Some(window);
        }
        let (name, states) = join(self.name(frame), self.states(frame)).await;
        let titled = own.iter().find(|window| window["title"].as_str() == Some(&name));
        let active = || own.iter().find(|w| states & ACTIVE != 0 && w["focused"] == true);
        titled.or_else(active).copied()
    }

    async fn app(&self, app: &Id, windows: &[Value], only: Option<u64>) -> Vec<(u64, Vec<Line>)> {
        let bus = ("org.freedesktop.DBus".to_string(), app.1.clone());
        let pid =
            self.call::<_, u32>(&bus, "org.freedesktop.DBus", "GetConnectionUnixProcessID", &app.0);
        let Ok(pid) = pid.await else {
            return Vec::new();
        };
        let own: Vec<_> =
            windows.iter().filter(|w| w["pid"].as_u64() == Some(pid.into())).collect();
        if own.is_empty() {
            return Vec::new();
        }
        let toolkit = |name| self.property::<String>(app, "org.a11y.atspi.Application", name);
        let (name, version) = join(toolkit("ToolkitName"), toolkit("Version")).await;
        let gtk4 = name.is_some_and(|name| name.eq_ignore_ascii_case("gtk"))
            && version.is_some_and(|version| version.starts_with("4."));
        let mut out = Vec::new();
        for frame in self.children(app).await {
            let Some(window) = self.window(&frame, &own).await else {
                continue;
            };
            let id = window["id"].as_u64().unwrap_or(0);
            if only.is_some_and(|only| only != id) {
                continue;
            }
            // Qt does not count the title bar it draws
            let size = |name: &str| window[name].as_i64().unwrap_or(0) as i32;
            let shift = self.place(&frame).await.map_or((0, 0), |place| {
                let side = ((size("width") - place.width) / 2).max(0);
                (side, (size("height") - place.height - side).max(0))
            });
            let count = AtomicUsize::new(0);
            let on = On { window: id, shift, count: &count, gtk4 };
            out.push((id, self.walk(&frame, false, &on).await));
        }
        out
    }

    fn once(&self, socket: &Path, only: Option<u64>) -> Result<Vec<Line>> {
        let reply = jff::ask(socket, "windows")?;
        let windows = reply["windows"].as_array().cloned().unwrap_or_default();
        let root =
            ("org.a11y.atspi.Registry".into(), "/org/a11y/atspi/accessible/root".try_into()?);
        let told: Vec<_> = zbus::block_on(async {
            let apps = self.children(&root).await;
            join_all(apps.iter().map(|app| self.app(app, &windows, only))).await
        });
        let told: Vec<_> = told.into_iter().flatten().collect();
        let mut out = Vec::new();
        for window in &windows {
            let id = window["id"].as_u64().unwrap_or(0);
            if only.is_some_and(|only| only != id) {
                continue;
            }
            let mut lines: Vec<_> =
                told.iter().filter(|part| part.0 == id).flat_map(|part| part.1.clone()).collect();
            lines.dedup();
            out.push(Line::Window(id, title(id, window), lines.is_empty()));
            out.append(&mut lines);
        }
        Ok(out)
    }

    /// Gives what can be used its numbers.
    fn count(&mut self, lines: &[Line]) {
        let used = lines.iter().filter_map(|line| match line {
            Line::Use(element) => Some(element.clone()),
            _ => None,
        });
        self.found = used.collect();
    }

    /// Everything there is to use, each with its number, once it stopped changing.
    pub fn look(&mut self, socket: &Path, only: Option<u64>) -> Result<String> {
        let start = Instant::now();
        let mut lines = self.once(socket, only)?;
        loop {
            sleep(Duration::from_millis(100));
            let now = self.once(socket, only)?;
            let same = now == lines;
            lines = now;
            // Some only begin to tell when they are asked. Those that never do are waited for once.
            let silent = |line: &Line| matches!(line, Line::Window(id, _, true) if !self.silent.contains(id));
            let silent = lines.iter().any(silent);
            let wait = if silent { SPEAK } else { SETTLE };
            if start.elapsed() > wait || same && !silent && !lines.is_empty() {
                break;
            }
        }
        if lines.is_empty() {
            refuse!("{}", only.map_or("no window is open".into(), |id| format!("no window {id}")));
        }
        self.count(&lines);
        let mut number = 0;
        let mut out = Vec::new();
        for line in lines {
            out.push(match line {
                Line::Window(_, title, false) => title,
                Line::Window(id, title, true) => {
                    self.silent.insert(id);
                    format!("{title}: tells nothing about itself, use jff_test_screenshot")
                }
                Line::Words(words) => format!("  {words:?}"),
                Line::Use(element) => {
                    number += 1;
                    format!("  {number} {}", element.says())
                }
            });
        }
        let more = out.len().saturating_sub(LINES);
        out.truncate(LINES);
        if more > 0 {
            out.push(format!("  and {more} more, look at one window: `look ID`"));
        }
        Ok(out.join("\n"))
    }

    /// The element with this number, or with this name.
    fn pick(&mut self, socket: &Path, what: &str, field: bool) -> Result<Element> {
        if let Ok(number) = what.parse::<usize>() {
            let Some(element) = number.checked_sub(1).and_then(|n| self.found.get(n)) else {
                refuse!("no number {number}, `look` first");
            };
            return Ok(element.clone());
        }
        let wanted = what.to_lowercase();
        let end = Instant::now() + SPEAK;
        loop {
            let lines = self.once(socket, None)?;
            self.count(&lines);
            let mut fits = named(&self.found, &wanted, field);
            if fits.len() > 1 {
                let focused = jff::ask(socket, "focused")?["window"]["id"].as_u64();
                let here = |fit: &&(usize, &Element)| Some(fit.1.window) == focused;
                if fits.iter().filter(here).count() == 1 {
                    fits.retain(|fit| here(&fit));
                }
            }
            match fits[..] {
                [(_, element)] => return Ok(element.clone()),
                [] if Instant::now() < end => sleep(Duration::from_millis(100)),
                [] => refuse!("nothing is called {what:?}"),
                ref several => {
                    let line = |(number, element): &(usize, &Element)| {
                        format!("{number} {} in window {}", element.says(), element.window)
                    };
                    let list: Vec<_> = several.iter().take(10).map(line).collect();
                    refuse!("several are called {what:?}, use a number:\n  {}", list.join("\n  "));
                }
            }
        }
    }

    /// To an item of an open popup with the arrow keys.
    fn step_to(&self, socket: &Path, element: &Element) -> Result<()> {
        let mut now = Vec::new();
        for line in self.once(socket, Some(element.window))? {
            if let Line::Use(item) = line {
                now.extend((item.adrift && item.role == element.role).then_some(item));
            }
        }
        let Some(to) = now.iter().position(|item| item.id == element.id) else {
            refuse!("{} is gone", element.says());
        };
        let from = now.iter().position(|item| item.states & FOCUSED != 0);
        let (key, times) = match from {
            Some(from) if from > to => ("Up", from - to),
            Some(from) => ("Down", to - from),
            None => ("Down", to + 1),
        };
        for _ in 0..times {
            jff::ask(socket, &format!("type-key {key}"))?;
        }
        jff::ask(socket, "type-key Return")?;
        Ok(())
    }

    fn press_it(&self, socket: &Path, element: &Element) -> Result<()> {
        if element.states & (ENABLED | SENSITIVE) == 0 {
            refuse!("{} cannot be used now", element.says());
        }
        if element.adrift && !element.role.contains("button") {
            return self.step_to(socket, element);
        }
        let info = &jff::ask(socket, &format!("window-info {}", element.window))?["window"];
        let number = |name: &str| info[name].as_i64().unwrap_or(0) as i32;
        let place = &element.place;
        // GTK 4 says where the content of a button begins: a bit before the middle is right for all
        let (x, y) = (place.x + place.width * 2 / 5, place.y + place.height * 2 / 5);
        if (0..number("width")).contains(&x) && (0..number("height")).contains(&y) {
            if info["focused"] != true {
                jff::ask(socket, &format!("focus {}", element.window))?;
            }
            jff::ask(socket, &format!("move-cursor {} {}", number("x") + x, number("y") + y))?;
            jff::ask(socket, "click left")?;
            return Ok(());
        }
        let done: bool = zbus::block_on(self.call(&element.id, ACTION, "DoAction", &0))?;
        if !done {
            refuse!("{} is out of sight and does not let itself be pressed", element.says());
        }
        Ok(())
    }

    pub fn press(&mut self, socket: &Path, what: &str) -> Result<()> {
        let element = self.pick(socket, what, false)?;
        self.press_it(socket, &element)
    }

    pub fn fill(&mut self, socket: &Path, what: &str, text: &str) -> Result<()> {
        let element = self.pick(socket, what, true)?;
        if element.value.is_none() {
            refuse!("{} takes no text", element.says());
        }
        self.press_it(socket, &element)?;
        sleep(Duration::from_millis(50));
        let set =
            zbus::block_on(self.call::<_, bool>(&element.id, EDITABLE, "SetTextContents", &text));
        let end = Instant::now() + Duration::from_millis(400);
        while set.is_ok() && Instant::now() < end {
            if zbus::block_on(self.text(&element.id)).as_deref() == Some(text) {
                return Ok(());
            }
            sleep(Duration::from_millis(40));
        }
        jff::ask(socket, "type-key ctrl+a")?;
        jff::ask(socket, "type-key BackSpace")?;
        type_text(socket, text)
    }
}

/// Those with this name, or else those with it in their name, and their numbers.
fn named<'a>(found: &'a [Element], wanted: &str, field: bool) -> Vec<(usize, &'a Element)> {
    let all = || (1..).zip(found).filter(|(_, element)| !field || element.value.is_some());
    let exact: Vec<_> = all().filter(|(_, e)| e.name.to_lowercase() == wanted).collect();
    if exact.is_empty() {
        return all().filter(|(_, e)| e.name.to_lowercase().contains(wanted)).collect();
    }
    exact
}

fn title(id: u64, window: &Value) -> String {
    let text = |name: &str| window[name].as_str().unwrap_or_default();
    let focused = if window["focused"] == true { ", focused" } else { "" };
    format!("window {id} {} {:?}{focused}", text("app_id"), cut(text("title"), WORDS))
}

/// Into whatever has the focus.
pub fn type_text(socket: &Path, text: &str) -> Result<()> {
    if !text.is_ascii() {
        return wayland::type_any(&socket.with_file_name(jff::display(socket)), text);
    }
    for letter in text.chars() {
        let key = match letter {
            '\n' => "Return".to_string(),
            '\t' => "Tab".to_string(),
            letter if letter.is_ascii_alphanumeric() => letter.to_string(),
            letter => format!("U{:04X}", u32::from(letter)),
        };
        jff::ask(socket, &format!("type-key {key}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(role: &'static str, name: &str, value: Option<&str>, states: u64) -> Element {
        Element {
            id: (String::new(), "/a".try_into().unwrap()),
            window: 1,
            role,
            name: name.into(),
            value: value.map(str::to_string),
            states,
            place: Place { x: 0, y: 0, width: 1, height: 1 },
            adrift: false,
        }
    }

    #[test]
    fn a_name_is_found_whole_before_in_parts() {
        let found = [
            element("button", "Save as…", None, 0),
            element("button", "Save", None, 0),
            element("field", "Name", Some(""), 0),
            element("checkbox", "Remember my name", None, 0),
        ];
        let numbers = |wanted, field| -> Vec<usize> {
            named(&found, wanted, field).iter().map(|(number, _)| *number).collect()
        };
        assert_eq!(numbers("save", false), [2]);
        assert_eq!(numbers("sav", false), [1, 2]);
        assert_eq!(numbers("name", false), [3]);
        assert_eq!(numbers("remember", true), [0; 0]);
    }

    #[test]
    fn it_says_what_matters() {
        let on = SENSITIVE | CHECKED | FOCUSED;
        assert_eq!(
            element("checkbox", "Agree", None, on).says(),
            "checkbox \"Agree\", checked, focused"
        );
        assert_eq!(element("field", "", Some("a\n b"), ENABLED).says(), "field = \"a b\"");
        assert_eq!(element("button", "Go", None, SHOWING).says(), "button \"Go\", disabled");
    }
}
