//! The game's interface: text, bars, messages, menus, inventory, the game's own keys and touch buttons ([`Ui`],
//! decision 0036). Drawn by the page over the canvas (sharp text in any language, no font in the wasm). It is not
//! part of `we snapshot` pictures, and natively nothing is drawn (keys work).

use crate::config::RunConfig;
use crate::page;
use bevy::prelude::*;
use serde_json::{Value, json};

/// The interface. Say what should be on the screen, as often as you like: only changes reach the page.
///
/// ```ignore
/// fn hud(mut ui: ResMut<Ui>, me: Res<Me>) {
///     ui.bar("health", Anchor::TopLeft, "Health", me.health);
///     ui.label("aim", Anchor::Center, "·");
/// }
/// fn menu(mut ui: ResMut<Ui>) {
///     if ui.menu_requested() {
///         ui.open(Panel::new("pause", "Pause").closable().button("resume", "Resume").button("quit", "To the title"));
///     }
///     if ui.clicked("resume") { ui.close(); }
/// }
/// fn take(mut ui: ResMut<Ui>) {
///     ui.action("take", KeyCode::KeyE, "Take");      // key E, a round button on touch screens
///     if ui.pressed("take") { ui.toast("Got the key", 2.5); }
/// }
/// ```
#[derive(Resource, Clone, Debug)]
pub struct Ui {
    items: Vec<Item>,
    toasts: Vec<(u32, String, f32)>,
    toast_n: u32,
    actions: Vec<Action>,
    panel: Option<Panel>,
    menu_button: bool,
    css: String,
    // this frame
    clicked: Vec<String>,
    closed: Option<String>,
    menu: bool,
    slid: Vec<(String, f32)>,
    /// We paused the clock (and nobody else).
    paused: bool,
    sent: String,
}

/// Where on the screen; things at one anchor stack in the order they were first shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    fn css(self) -> &'static str {
        match self {
            Anchor::TopLeft => "top-left",
            Anchor::Top => "top",
            Anchor::TopRight => "top-right",
            Anchor::Left => "left",
            Anchor::Center => "center",
            Anchor::Right => "right",
            Anchor::BottomLeft => "bottom-left",
            Anchor::Bottom => "bottom",
            Anchor::BottomRight => "bottom-right",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Item {
    id: String,
    at: Anchor,
    text: String,
    /// `Some` = a bar.
    bar: Option<f32>,
    color: String,
}

#[derive(Clone, Debug)]
struct Action {
    id: String,
    key: KeyCode,
    label: String,
    touch_held: bool,
    held: bool,
    pressed: bool,
}

/// A window over the game: menu, inventory, dialogue, settings. While one is open the player does not move, keys
/// and the mouse belong to it, and game time stands still unless [`Panel::live`].
#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    id: String,
    title: String,
    text: String,
    slots: Vec<Value>,
    sliders: Vec<(String, String, f32)>,
    buttons: Vec<(String, String, bool)>,
    close: Vec<String>,
    live: bool,
}

impl Panel {
    pub fn new(id: &str, title: &str) -> Panel {
        Panel { id: id.into(), title: title.into(), text: String::new(), slots: vec![], sliders: vec![], buttons: vec![], close: vec![], live: false }
    }
    /// A paragraph under the title (`\n` = new line).
    pub fn text(mut self, text: &str) -> Panel {
        self.text = text.into();
        self
    }
    /// A button; ask `ui.clicked(id)`.
    pub fn button(mut self, id: &str, label: &str) -> Panel {
        self.buttons.push((id.into(), label.into(), true));
        self
    }
    /// A button that cannot be pressed now ("Continue" without a save).
    pub fn button_if(mut self, on: bool, id: &str, label: &str) -> Panel {
        self.buttons.push((id.into(), label.into(), on));
        self
    }
    /// A cell of the inventory grid; `count` 1 shows no number. Ask `ui.clicked(id)`.
    pub fn slot(mut self, id: &str, label: &str, count: u32) -> Panel {
        self.slots.push(json!({ "id": id, "label": label, "count": count, "icon": "", "selected": false }));
        self
    }
    /// Picture (`web/assets/<path>`) of the slot added last.
    pub fn icon(mut self, path: &str) -> Panel {
        if let Some(s) = self.slots.last_mut() {
            s["icon"] = json!(format!("assets/{path}"));
        }
        self
    }
    /// Outlines the slot added last.
    pub fn selected(mut self, on: bool) -> Panel {
        if let Some(s) = self.slots.last_mut() {
            s["selected"] = json!(on);
        }
        self
    }
    /// A slider 0..=1; read `ui.slider(id)`.
    pub fn slider(mut self, id: &str, label: &str, value: f32) -> Panel {
        self.sliders.push((id.into(), label.into(), value.clamp(0.0, 1.0)));
        self
    }
    /// Escape closes it, and a cross in its corner (touch screens have no Escape).
    pub fn closable(self) -> Panel {
        self.close_key(KeyCode::Escape)
    }
    /// This key closes it too (the one that opened the inventory).
    pub fn close_key(mut self, key: KeyCode) -> Panel {
        // Bevy names keys like the web does: KeyI, Escape
        self.close.push(format!("{key:?}"));
        self
    }
    /// Game time goes on behind the panel.
    pub fn live(mut self) -> Panel {
        self.live = true;
        self
    }
    fn json(&self) -> Value {
        json!({
            "id": self.id, "title": self.title, "text": self.text, "slots": self.slots, "close": self.close,
            "sliders": self.sliders.iter().map(|(id, l, v)| json!({ "id": id, "label": l, "value": v })).collect::<Vec<_>>(),
            "buttons": self.buttons.iter().map(|(id, l, on)| json!({ "id": id, "label": l, "on": on })).collect::<Vec<_>>(),
        })
    }
}

impl Default for Ui {
    fn default() -> Self {
        let mut ui = Ui {
            items: vec![],
            toasts: vec![],
            toast_n: 0,
            actions: vec![],
            panel: None,
            menu_button: false,
            css: String::new(),
            clicked: vec![],
            closed: None,
            menu: false,
            slid: vec![],
            paused: false,
            sent: String::new(),
        };
        // an empty interface is what the page already shows
        ui.sent = ui.json();
        ui
    }
}

impl Ui {
    fn put(&mut self, item: Item) {
        match self.items.iter_mut().find(|i| i.id == item.id && i.bar.is_some() == item.bar.is_some()) {
            Some(i) => *i = item,
            None => self.items.push(item),
        }
    }
    /// Shows or changes a text (`\n` = new line).
    pub fn label(&mut self, id: &str, at: Anchor, text: &str) {
        self.put(Item { id: id.into(), at, text: text.into(), bar: None, color: String::new() });
    }
    /// Shows or changes a bar filled to `value` (0..=1) under a small text.
    pub fn bar(&mut self, id: &str, at: Anchor, text: &str, value: f32) {
        // whole thousandths: a bar that moves less is not news
        let value = if value.is_finite() { (value.clamp(0.0, 1.0) * 1000.0).round() / 1000.0 } else { 0.0 };
        let color = self.items.iter().find(|i| i.id == id).map(|i| i.color.clone()).unwrap_or_default();
        self.put(Item { id: id.into(), at, text: text.into(), bar: Some(value), color });
    }
    /// Colour of a bar already shown.
    pub fn bar_color(&mut self, id: &str, color: Color) {
        let c = color.to_srgba().to_hex();
        self.items.iter_mut().filter(|i| i.id == id && i.bar.is_some()).for_each(|i| i.color = c.clone());
    }
    /// Takes a label or bar off the screen.
    pub fn hide(&mut self, id: &str) {
        self.items.retain(|i| i.id != id);
    }
    /// A message at the top for `seconds` of real time.
    pub fn toast(&mut self, text: &str, seconds: f32) {
        self.toast_n += 1;
        self.toasts.push((self.toast_n, text.into(), seconds));
    }

    /// Opens a panel in place of the one open. Calling it again with a changed panel of the same id redraws it.
    pub fn open(&mut self, panel: Panel) {
        self.panel = Some(panel);
    }
    /// Closes the open panel.
    pub fn close(&mut self) {
        self.panel = None;
    }
    pub fn is_open(&self, id: &str) -> bool {
        self.panel.as_ref().is_some_and(|p| p.id == id)
    }
    /// Is any panel open? (The player stands still then.)
    pub fn any_open(&self) -> bool {
        self.panel.is_some()
    }
    /// A panel button or slot was clicked this frame.
    pub fn clicked(&self, id: &str) -> bool {
        self.clicked.iter().any(|c| c == id)
    }
    /// The player closed this panel (Escape, its key) this frame. Not sent for [`Ui::close`].
    pub fn closed(&self, id: &str) -> bool {
        self.closed.as_deref() == Some(id)
    }
    /// New value of a slider moved this frame.
    pub fn slider(&self, id: &str) -> Option<f32> {
        self.slid.iter().rev().find(|s| s.0 == id).map(|s| s.1)
    }

    /// The player wants the menu, this frame: Escape, the mouse let go, the tab hidden, the touch menu button
    /// ([`Ui::menu_button`]). Never while a panel is open.
    pub fn menu_requested(&self) -> bool {
        self.menu
    }
    /// Shows a menu button on touch screens (top right).
    pub fn menu_button(&mut self, on: bool) {
        self.menu_button = on;
    }

    /// Declares a game action: a key, and a round button with `label` on touch screens (short: 5-6 letters fit).
    /// Call it once or every frame; `label` may change. The first ten get a button.
    pub fn action(&mut self, id: &str, key: KeyCode, label: &str) {
        match self.actions.iter_mut().find(|a| a.id == id) {
            Some(a) => {
                a.key = key;
                if a.label != label {
                    a.label = label.into();
                }
            }
            None => self.actions.push(Action { id: id.into(), key, label: label.into(), touch_held: false, held: false, pressed: false }),
        }
    }
    /// Takes an action (and its button) away.
    pub fn remove_action(&mut self, id: &str) {
        self.actions.retain(|a| a.id != id);
    }
    /// The action's key or button went down this frame.
    pub fn pressed(&self, id: &str) -> bool {
        self.actions.iter().any(|a| a.id == id && a.pressed)
    }
    pub fn held(&self, id: &str) -> bool {
        self.actions.iter().any(|a| a.id == id && a.held)
    }

    /// The game's own CSS for the interface: classes `we-label`, `we-bar`, `we-toast`, `we-panel`, `we-slots`,
    /// `we-buttons`, `we-act`; one element by `[data-id=health]`. Never build it from player input.
    pub fn style(&mut self, css: &str) {
        if self.css != css {
            self.css = css.into();
        }
    }

    fn json(&self) -> String {
        let items = self.items.iter().map(|i| match i.bar {
            Some(v) => json!({ "kind": "bar", "id": i.id, "at": i.at.css(), "text": i.text, "value": v, "color": i.color }),
            None => json!({ "kind": "label", "id": i.id, "at": i.at.css(), "text": i.text }),
        });
        let toasts = self.toasts.iter().map(|t| json!({ "kind": "toast", "id": t.0.to_string(), "at": "top", "text": t.1 }));
        json!({
            "css": self.css, "items": items.chain(toasts).collect::<Vec<_>>(), "menu": self.menu_button,
            "actions": self.actions.iter().map(|a| json!({ "id": a.id, "label": a.label })).collect::<Vec<_>>(),
            "panel": self.panel.as_ref().map(Panel::json),
        })
        .to_string()
    }

    /// Takes in what the page saw and the keys of this frame.
    fn take(&mut self, events: &[String], down: impl Fn(KeyCode) -> bool, just: impl Fn(KeyCode) -> bool) {
        self.clicked.clear();
        self.slid.clear();
        self.closed = None;
        self.menu = false;
        let mut tapped: Vec<&str> = Vec::new();
        for e in events {
            let mut p = e.split('\n');
            let (what, id) = (p.next().unwrap_or(""), p.next().unwrap_or(""));
            match what {
                "click" => self.clicked.push(id.into()),
                "slide" => {
                    if let Some(v) = p.next().and_then(|v| v.parse::<f32>().ok()) {
                        // the panel remembers it, so that a redraw does not throw the knob back
                        if let Some(s) = self.panel.iter_mut().flat_map(|p| &mut p.sliders).find(|s| s.0 == id) {
                            s.2 = v;
                        }
                        self.slid.push((id.into(), v));
                    }
                }
                "close" if self.is_open(id) => {
                    self.panel = None;
                    self.closed = Some(id.into());
                }
                "menu" => self.menu = self.panel.is_none(),
                "down" | "up" => {
                    if let Some(a) = self.actions.iter_mut().find(|a| a.id == id) {
                        a.touch_held = what == "down";
                        // a tap shorter than a frame is still a press
                        if what == "down" {
                            tapped.push(id);
                        }
                    }
                }
                _ => {}
            }
        }
        let open = self.panel.is_some();
        for a in &mut self.actions {
            a.pressed = !open && (just(a.key) || tapped.contains(&a.id.as_str()));
            a.held = !open && (down(a.key) || a.touch_held || a.pressed);
        }
    }
}

/// Before everything in `Update`: the whole frame sees the same input.
fn collect(mut ui: ResMut<Ui>, keys: Res<ButtonInput<KeyCode>>, cfg: Res<RunConfig>) {
    let events = if cfg.deterministic() { Vec::new() } else { page::ui_events() };
    let ui = ui.bypass_change_detection();
    ui.take(&events, |k| keys.pressed(k), |k| keys.just_pressed(k));
    // natively nobody draws the panel: at least let its keys close it
    if cfg!(not(target_arch = "wasm32"))
        && let Some(p) = &ui.panel
        && let Some(id) = p.close.iter().any(|c| keys.get_just_pressed().any(|k| format!("{k:?}") == *c)).then(|| p.id.clone())
    {
        ui.panel = None;
        ui.closed = Some(id);
    } else if cfg!(not(target_arch = "wasm32")) && keys.just_pressed(KeyCode::Escape) && ui.panel.is_none() {
        ui.menu = true;
    }
}

/// After `Update`: shows what changed, stops and starts the clock.
fn show(mut ui: ResMut<Ui>, mut clock: ResMut<Time<Virtual>>, real: Res<Time<Real>>, cfg: Res<RunConfig>) {
    if cfg.deterministic() {
        return;
    }
    // a measured run must not stop at a title screen nobody clicks (`?ui=1` = it may)
    let auto = cfg.run.is_some() && cfg.get("ui").as_deref() != Some("1");
    let ui = ui.bypass_change_detection();
    if auto {
        ui.panel = None;
    }
    let dt = real.delta_secs().min(0.5);
    ui.toasts.retain_mut(|t| {
        t.2 -= dt;
        t.2 > 0.0
    });
    let stop = ui.panel.as_ref().is_some_and(|p| !p.live);
    if stop && !clock.is_paused() {
        clock.pause();
        ui.paused = true;
    } else if !stop && ui.paused {
        clock.unpause();
        ui.paused = false;
    }
    let now = ui.json();
    if now != ui.sent {
        page::ui_apply(&now, auto);
        ui.sent = now;
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<Ui>()
        .add_systems(PreUpdate, collect.after(bevy::input::InputSystems))
        .add_systems(PostUpdate, show);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet(ui: &mut Ui, events: &[&str]) {
        ui.take(&events.iter().map(|e| e.to_string()).collect::<Vec<_>>(), |_| false, |_| false);
    }

    #[test]
    fn saying_the_same_again_is_not_news() {
        let mut ui = Ui::default();
        assert_eq!(ui.json(), ui.sent);
        ui.label("aim", Anchor::Center, "·");
        ui.bar("hp", Anchor::TopLeft, "Здоровье", 0.5);
        ui.bar_color("hp", Color::srgb(1.0, 0.0, 0.0));
        let a = ui.json();
        ui.bar("hp", Anchor::TopLeft, "Здоровье", 0.50001);
        ui.label("aim", Anchor::Center, "·");
        assert_eq!(ui.json(), a);
        let v: Value = serde_json::from_str(&a).unwrap();
        assert_eq!((v["items"][1]["value"].as_f64(), v["items"][1]["color"].as_str()), (Some(0.5), Some("#FF0000")));
        ui.bar("hp", Anchor::TopLeft, "", f32::NAN);
        ui.hide("aim");
        let v: Value = serde_json::from_str(&ui.json()).unwrap();
        assert_eq!((v["items"].as_array().unwrap().len(), v["items"][0]["value"].as_f64()), (1, Some(0.0)));
    }

    #[test]
    fn panel_clicks_sliders_and_closing() {
        let mut ui = Ui::default();
        ui.open(Panel::new("bag", "Сумка").close_key(KeyCode::KeyI).closable().slot("key", "Ключ", 2).icon("key.png").selected(true).slider("music", "Музыка", 0.8).button_if(false, "x", "X"));
        let v: Value = serde_json::from_str(&ui.json()).unwrap();
        assert_eq!(v["panel"]["close"], json!(["KeyI", "Escape"]));
        assert_eq!(v["panel"]["slots"][0], json!({ "id": "key", "label": "Ключ", "count": 2, "icon": "assets/key.png", "selected": true }));
        quiet(&mut ui, &["click\nkey", "slide\nmusic\n0.25", "menu"]);
        assert!(ui.clicked("key") && !ui.clicked("x") && !ui.menu_requested() && ui.slider("music") == Some(0.25));
        assert_eq!(serde_json::from_str::<Value>(&ui.json()).unwrap()["panel"]["sliders"][0]["value"].as_f64(), Some(0.25));
        quiet(&mut ui, &["close\nother"]);
        assert!(ui.is_open("bag") && !ui.clicked("key") && ui.slider("music").is_none());
        quiet(&mut ui, &["close\nbag"]);
        assert!(!ui.any_open() && ui.closed("bag"));
        quiet(&mut ui, &["menu"]);
        assert!(ui.menu_requested() && !ui.closed("bag"));
    }

    #[test]
    fn actions_by_key_and_by_touch_but_not_under_a_panel() {
        let mut ui = Ui::default();
        ui.action("take", KeyCode::KeyE, "Взять");
        ui.take(&[], |k| k == KeyCode::KeyE, |k| k == KeyCode::KeyE);
        assert!(ui.pressed("take") && ui.held("take"));
        ui.take(&[], |k| k == KeyCode::KeyE, |_| false);
        assert!(!ui.pressed("take") && ui.held("take"));
        quiet(&mut ui, &["down\ntake", "up\ntake"]);
        assert!(ui.pressed("take"), "a tap within one frame");
        quiet(&mut ui, &[]);
        assert!(!ui.held("take"));
        ui.open(Panel::new("p", ""));
        ui.take(&["down\ntake".into()], |_| true, |_| true);
        assert!(!ui.pressed("take") && !ui.held("take"));
    }
}
