//! The menu of the right button. Everything the player can do is in it, so no key has to be known.

use arke_ui::assets::Icon;
use arke_ui::components::MenuRow;
use arke_ui::motion;
use arke_ui::theme;
use comun::{f, t};
use gpui::{AnyElement, Context, Pixels, Point, SharedString, Size, Window, deferred, div, point, prelude::*, px};

use crate::container::Kind;
use crate::list::Repeat;
use crate::picture::{CUTS, SHAPES};
use crate::{Act, Films, clock, times};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Play,
    Sound,
    Words,
    Picture,
    Shape,
    Cut,
    Chapters,
    List,
    Open,
}

enum Item {
    Do { text: SharedString, icon: Option<Icon>, keys: &'static str, on: bool, can: bool, act: Act },
    More { text: &'static str, icon: Icon, part: Part },
    Line,
}

pub struct Menu {
    at: Point<Pixels>,
    open: Option<Part>,
    /// The one the mouse is on; it opens once the mouse stayed a little.
    want: Option<Part>,
}

const WIDE: f32 = 270.;
const WIDER: f32 = 330.;
const LINE: f32 = 9.;

fn row(text: impl Into<SharedString>, keys: &'static str, act: Act) -> Item {
    Item::Do { text: text.into(), icon: None, keys, on: false, can: true, act }
}
impl Item {
    fn icon(mut self, i: Icon) -> Self {
        if let Self::Do { icon, .. } = &mut self {
            *icon = Some(i);
        }
        self
    }
    fn on(mut self, yes: bool) -> Self {
        if let Self::Do { on, .. } = &mut self {
            *on = yes;
        }
        self
    }
    fn can(mut self, yes: bool) -> Self {
        if let Self::Do { can, .. } = &mut self {
            *can = yes;
        }
        self
    }
}

fn high(items: &[Item]) -> f32 {
    f32::from(theme::s_4()) * 2. + items.iter().map(|i| if matches!(i, Item::Line) { LINE } else { f32::from(theme::h_ctl_md()) }).sum::<f32>()
}

impl Films {
    pub fn open_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(Menu { at, open: None, want: None });
        cx.notify();
    }

    fn first(&self) -> Vec<Item> {
        let open = self.path.is_some();
        let plays = open && !self.now.failed;
        let film = plays && !self.song();
        let mut all = vec![];
        if plays {
            // The empty place sets it apart from the "Pornește" of other programs, which is not "Play".
            all.push(if self.now.playing { row(t("Pauză"), t("Spațiu"), Act::Toggle).icon(Icon::Pause) } else { row(f("Pornește{}", &[&""]), t("Spațiu"), Act::Toggle).icon(Icon::PlayBadge) });
        }
        if self.list.files().len() > 1 {
            all.push(row(t("Cel dinainte"), "P", Act::Previous).icon(Icon::ArrowLeft).can(self.list.has_before()));
            all.push(row(t("Următorul"), "N", Act::Next).icon(Icon::ArrowRight).can(self.list.has_after()));
        }
        if !all.is_empty() {
            all.push(Item::Line);
        }
        if plays {
            all.push(Item::More { text: t("Redare"), icon: Icon::Clock, part: Part::Play });
            all.push(Item::More { text: t("Sunet"), icon: Icon::Volume, part: Part::Sound });
        }
        if film {
            all.push(Item::More { text: t("Subtitrare"), icon: Icon::Font, part: Part::Words });
            all.push(Item::More { text: t("Imagine"), icon: Icon::Image, part: Part::Picture });
            all.push(Item::More { text: t("Proporții"), icon: Icon::Dimensions, part: Part::Shape });
            all.push(Item::More { text: t("Decupare"), icon: Icon::Cut, part: Part::Cut });
        }
        if !self.chapters().is_empty() {
            all.push(Item::More { text: t("Capitole"), icon: Icon::ViewColumns, part: Part::Chapters });
        }
        all.push(Item::More { text: t("Listă"), icon: Icon::ViewList, part: Part::List });
        all.push(Item::More { text: t("Deschide"), icon: Icon::Folder, part: Part::Open });
        all.push(Item::Line);
        if open {
            all.push(row(t("Despre fișier"), "Ctrl+I", Act::About).icon(Icon::Info));
        }
        all.push(row(t("Taste"), "F1", Act::Keys).icon(Icon::Menu));
        all
    }

    fn part(&self, part: Part) -> Vec<Item> {
        match part {
            Part::Play => vec![
                row(f("Viteza este {}", &[&times(self.rate)]), "", Act::Normal).can(false),
                row(t("Mai repede"), "]", Act::Rate(0.1)),
                row(t("Mai încet"), "[", Act::Rate(-0.1)),
                row(t("Viteza normală"), "=", Act::Normal).on((self.rate - 1.).abs() < 0.001),
                Item::Line,
                row(t("Cadrul următor"), "E", Act::Frame).can(!self.song()),
                row(t("Mergi la un moment…"), "Ctrl+T", Act::AskTime),
                row(t("Înapoi un minut"), "Ctrl+←", Act::Jump(-60.)),
                row(t("Înainte un minut"), "Ctrl+→", Act::Jump(60.)),
                Item::Line,
                match self.marks {
                    (None, _) => row(t("Repetă o parte: începe aici"), "X", Act::Mark),
                    (Some(a), None) => row(f("Repetă de la {} până aici", &[&clock(a)]), "X", Act::Mark),
                    (Some(_), Some(_)) => row(t("Nu mai repeta partea"), "X", Act::Mark).on(true),
                },
            ],
            Part::Sound => {
                let mut all: Vec<Item> = self.sounds.iter().enumerate().map(|(i, s)| row(self.sound_name(i), if i == 0 && self.sounds.len() > 1 { "B" } else { "" }, Act::Sound(s.stream)).on(s.on)).collect();
                if !all.is_empty() {
                    all.push(Item::Line);
                }
                // Slower and quieter are the same words here; the empty place tells them apart.
                all.extend([row(t("Mai tare"), "↑", Act::Volume(0.05)), row(f("Mai încet{}", &[&""]), "↓", Act::Volume(-0.05)), row(t("Fără sunet"), "M", Act::Mute).on(self.muted)]);
                if !self.song() {
                    let some = !self.sounds.is_empty();
                    all.extend([
                        Item::Line,
                        row(t("Mai devreme"), "Shift+G", Act::SoundLater(-0.05)).can(some),
                        row(t("Mai târziu"), "Shift+H", Act::SoundLater(0.05)).can(some),
                        row(t("Odată cu imaginea"), "", Act::SoundOnTime).can(self.sound_delay != 0.),
                    ]);
                }
                all
            }
            Part::Words => {
                let mut all = vec![row(t("Fără subtitrare"), "S", Act::Words(None)).on(!self.subs_on || self.word.is_none())];
                all.extend(self.words.iter().enumerate().map(|(i, w)| {
                    let on = self.subs_on && self.word == Some(i);
                    let text = if w.readable { w.name.clone() } else { f("{} (imagini, nu se pot arăta)", &[&w.name]) };
                    row(text, if i == 0 && self.words.len() > 1 { "V" } else { "" }, Act::Words(Some(i))).on(on).can(w.readable)
                }));
                let some = self.word.is_some();
                all.extend([
                    row(t("Alege un fișier…"), "", Act::WordsFile).icon(Icon::Folder),
                    Item::Line,
                    row(t("Mai devreme"), "G", Act::Later(-0.05)).can(some),
                    row(t("Mai târziu"), "H", Act::Later(0.05)).can(some),
                    row(t("La timpul din fișier"), "", Act::OnTime).can(some && self.delay != 0.),
                    Item::Line,
                    row(t("Litere mai mari"), "Shift+↑", Act::Letters(10)),
                    row(t("Litere mai mici"), "Shift+↓", Act::Letters(-10)),
                ]);
                all
            }
            Part::Picture => vec![
                row(t("Fotografiază cadrul"), "Shift+S", Act::Photo).icon(Icon::Camera).can(self.now.seen),
                Item::Line,
                row(t("Mai aproape"), "Z", Act::Zoom(1.25)),
                row(t("Mai departe"), "Shift+Z", Act::Zoom(0.8)),
                row(t("Mărimea normală"), "", Act::ZoomNormal).on((self.zoom - 1.).abs() < 0.001),
                row(t("Rotește"), "T", Act::Turn).icon(Icon::Refresh),
                Item::Line,
                row(t("Tot ecranul"), "F", Act::Full).icon(Icon::Fullscreen),
                row(t("Fereastră mică"), "I", Act::Mini).icon(Icon::Window).on(self.mini.is_some()),
                row(t("Mereu deasupra"), "O", Act::Top).icon(Icon::Pin).on(self.top),
            ],
            Part::Shape => SHAPES.iter().enumerate().map(|(i, s)| row(t(s.0), if i == 0 { "A" } else { "" }, Act::Shape(i)).on(self.shape == i)).collect(),
            Part::Cut => CUTS.iter().enumerate().map(|(i, s)| row(t(s.0), if i == 0 { "C" } else { "" }, Act::Cut(i)).on(self.cut == i)).collect(),
            Part::Chapters => {
                let now = self.chapter();
                let all = self.chapters();
                all.iter().enumerate().map(|(i, c)| row(format!("{}  {}", clock(c.at), self.chapter_name(i)), "", Act::Chapter(i)).on(now == Some(i))).collect()
            }
            Part::List => {
                let some = !self.list.files().is_empty();
                vec![
                    row(t("Arată lista"), "L", Act::ShowList).icon(Icon::ViewList).on(self.side),
                    row(t("Adaugă fișiere…"), "", Act::Add).icon(Icon::Plus),
                    row(t("Golește lista"), "", Act::Clear).icon(Icon::Trash).can(some),
                    Item::Line,
                    row(t("Amestecă"), "R", Act::Shuffle).on(self.list.shuffle()),
                    row(t("Repetă toată lista"), "", Act::Repeat(Repeat::All)).on(self.list.repeat == Repeat::All),
                    row(t("Repetă fișierul ăsta"), "", Act::Repeat(Repeat::One)).on(self.list.repeat == Repeat::One),
                    Item::Line,
                    row(t("Salvează lista…"), "Ctrl+Y", Act::SaveList).icon(Icon::Update).can(some),
                ]
            }
            Part::Open => vec![
                row(t("Fișier…"), "Ctrl+O", Act::Open).icon(Icon::Open),
                row(t("Folder…"), "Ctrl+F", Act::OpenFolder).icon(Icon::Folder),
                row(t("Adresă de pe internet…"), "Ctrl+N", Act::AskAddress).icon(Icon::Globe),
            ],
        }
    }

    fn panel(&self, id: &'static str, items: Vec<Item>, wide: f32, room: f32, cx: &mut Context<Self>) -> AnyElement {
        let open = self.menu.as_ref().and_then(|m| m.open);
        let rows = items.into_iter().enumerate().map(|(i, item)| match item {
            Item::Line => div().h(px(LINE)).flex_none().flex().items_center().child(div().w_full().h_px().bg(theme::line())).into_any_element(),
            Item::Do { text, icon, keys, on, can, act } => {
                let mut r = MenuRow::new((id, i), text).checked(on).disabled(!can).on_click(cx.listener(move |this, _, window, cx| {
                    this.menu = None;
                    this.focus.focus(window, cx);
                    this.act(act, window, cx);
                }));
                if let Some(icon) = icon {
                    r = r.icon(icon);
                }
                if !keys.is_empty() {
                    r = r.shortcut(keys);
                }
                r.into_any_element()
            }
            Item::More { text, icon, part } => MenuRow::new((id, i), text)
                .icon(icon)
                .submenu(false)
                .highlighted(open == Some(part))
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    let Some(m) = &mut this.menu else { return };
                    m.want = over.then_some(part);
                    if *over {
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(std::time::Duration::from_millis(110)).await;
                            let _ = this.update(cx, |this, cx| {
                                if let Some(m) = this.menu.as_mut().filter(|m| m.want == Some(part)) {
                                    m.open = Some(part);
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(m) = &mut this.menu {
                        m.open = Some(part);
                        cx.notify();
                    }
                }))
                .into_any_element(),
        });
        div()
            .id(id)
            .w(px(wide))
            .max_h(px(room))
            .p(theme::s_4())
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .rounded(theme::r_12())
            .bg(theme::overlay())
            .shadow(theme::elev_menu())
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .children(rows)
            .into_any_element()
    }

    pub fn menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.menu.as_ref()?;
        let Size { width, height } = window.viewport_size();
        let (w, h) = (f32::from(width), f32::from(height));
        let room = h - 12.;
        // Kept inside the window, wherever the button was pressed.
        let keep = |v: f32, long: f32, all: f32| v.min(all - long - 6.).max(6.);
        let first = self.first();
        let at = (keep(f32::from(m.at.x), WIDE, w), keep(f32::from(m.at.y), high(&first), h));
        let second = m.open.map(|p| {
            let i = first.iter().position(|i| matches!(i, Item::More { part, .. } if *part == p)).unwrap_or(0);
            let items = self.part(p);
            let right = at.0 + WIDE - 4.;
            let x = if right + WIDER + 6. <= w { right } else if at.0 - WIDER + 4. >= 6. { at.0 - WIDER + 4. } else { keep(right, WIDER, w) };
            let y = keep(at.1 + high(&first[..i]) - f32::from(theme::s_4()) * 2., high(&items).min(room), h);
            let panel = self.panel("menu-more", items, WIDER.min(w - 12.), room, cx);
            div().absolute().left(px(x)).top(px(y)).child(motion::appear(div().child(panel), ("menu-more-in", p as usize), 0., 0.))
        });
        let panel = self.panel("menu", first, WIDE.min(w - 12.), room, cx);
        let close = cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
            this.menu = None;
            cx.stop_propagation();
            cx.notify();
        });
        Some(
            deferred(
                gpui::anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .id("menu-room")
                        .relative()
                        .w(width)
                        .h(height)
                        .occlude()
                        .on_any_mouse_down(close)
                        .child(div().absolute().left(px(at.0)).top(px(at.1)).on_any_mouse_down(|_, _, cx| cx.stop_propagation()).child(motion::appear(div().child(panel), "menu-in", 0., 0.)))
                        .children(second.map(|s| s.on_any_mouse_down(|_, _, cx| cx.stop_propagation()))),
                ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// What the file says of its sound track, or its number.
    pub fn sound_name(&self, i: usize) -> String {
        let mut inside = self.inside.iter().flat_map(|x| x.of(Kind::Sound));
        // The engine leaves out tracks it can't play, and then the two can't be matched.
        let t = if self.inside.iter().flat_map(|x| x.of(Kind::Sound)).count() == self.sounds.len() { inside.nth(i) } else { None };
        let s = &self.sounds[i];
        let code = t.map(|t| t.language.as_str()).filter(|l| !l.is_empty()).unwrap_or(&s.language);
        let name = t.map(|t| t.name.as_str()).filter(|l| !l.is_empty()).unwrap_or(&s.name);
        let codec = t.map(|t| t.said()).unwrap_or_default();
        named(code, name, &codec).unwrap_or_else(|| f("Pista {}", &[&(i + 1)]))
    }
}

/// `Română · Dublat · AC-3`, of what is known; nothing when neither language nor name are.
pub fn named(code: &str, name: &str, codec: &str) -> Option<String> {
    let language = crate::container::language(code).map(|l| t(l).to_owned()).unwrap_or_else(|| code.to_owned());
    let all: Vec<&str> = [language.as_str(), name.trim()].into_iter().filter(|s| !s.is_empty()).collect();
    if all.is_empty() {
        return None;
    }
    Some(all.into_iter().chain((!codec.is_empty()).then_some(codec)).collect::<Vec<_>>().join(" · "))
}

#[cfg(test)]
mod tests {
    use super::named;

    #[test]
    fn tracks_are_named_by_what_is_known() {
        assert_eq!(named("rum", "Dublat", "AAC").as_deref(), Some(format!("{} · Dublat · AAC", comun::t("Română")).as_str()));
        assert_eq!(named("tlh", "", "").as_deref(), Some("tlh"));
        assert_eq!(named("", " ", "AAC"), None);
    }
}
