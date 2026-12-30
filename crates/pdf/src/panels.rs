//! What opens around the pages: their list, the contents, the menu, signing, printing.

use std::sync::atomic::{AtomicBool, Ordering};

use arke_ui::components::dialog::DialogWidth;
use arke_ui::components::{Dialog, DialogButtons, Dropdown, DropdownOption, MenuRow, Segmented, Switch, dropdown, segment};
use foi::geom;
use foi::print::{self, Order};
use gpui::{ClickEvent, PathBuilder, img, point, uniform_list};

use super::*;

const SIDE: f32 = 190.;
const RECENT: &str = "Recente";
const SIGNED: &str = "Semnatura";
const KEPT: usize = 12;

/// The files opened last, those that are still there.
pub fn recent() -> Vec<PathBuf> {
    util::reg_text(HKEY_CURRENT_USER, KEY, RECENT).unwrap_or_default().split('|').filter(|p| !p.is_empty()).map(PathBuf::from).filter(|p| p.is_file()).collect()
}
pub fn remember(p: &Path) {
    let mut all = recent();
    all.retain(|o| o != p);
    all.insert(0, p.to_path_buf());
    all.truncate(KEPT);
    let text: Vec<String> = all.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let _ = util::reg_set_text(HKEY_CURRENT_USER, KEY, RECENT, &text.join("|"));
}

/// The signature as it is kept: `n:` and a name, or `l:` and the lines.
fn written(s: &Sign) -> Option<String> {
    match s {
        Sign::Name(n) => Some(format!("n:{n}")),
        Sign::Lines(all) => Some(format!("l:{}", all.iter().map(|l| l.iter().map(|p| format!("{:.1},{:.1}", p.x, p.y)).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(";"))),
        Sign::Picture(_) => None,
    }
}
fn kept(text: &str) -> Option<Sign> {
    if let Some(n) = text.strip_prefix("n:") {
        return (!n.trim().is_empty()).then(|| Sign::Name(n.to_owned()));
    }
    let point = |p: &str| {
        let (x, y) = p.split_once(',')?;
        Some(geom::Point::new(x.parse().ok()?, y.parse().ok()?))
    };
    let all: Vec<Vec<geom::Point>> = text.strip_prefix("l:")?.split(';').map(|l| l.split(' ').filter_map(point).collect()).filter(|l: &Vec<_>| !l.is_empty()).collect();
    (!all.is_empty()).then(|| Sign::Lines(Arc::new(all)))
}

pub struct Signing {
    typing: bool,
    lines: Vec<Vec<geom::Point>>,
    drawing: bool,
    pad: Rc<Cell<Bounds<Pixels>>>,
    name: Entity<TextInput>,
    kept: Option<Sign>,
}

impl Signing {
    pub fn new(window: &mut Window, cx: &mut Context<Pdfs>) -> Self {
        let name = cx.new(|cx| TextInput::new(t("Numele tău"), cx).key_stop());
        cx.subscribe_in(&name, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.sign(window, cx),
            InputEvent::Cancel => this.escape(window, cx),
            InputEvent::Changed => cx.notify(),
        })
        .detach();
        Self { typing: false, lines: vec![], drawing: false, pad: Rc::default(), name, kept: util::reg_text(HKEY_CURRENT_USER, KEY, SIGNED).and_then(|s| kept(&s)) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    All,
    This,
    Some,
}

pub struct Printing {
    printers: Vec<String>,
    at: usize,
    open: bool,
    which: Which,
    range: Entity<TextInput>,
    copies: u16,
    both_sides: bool,
    color: bool,
    /// The file to print into, for a printer that makes files.
    to: Option<PathBuf>,
    /// Set while pages are going to the printer; raising it ends that.
    stop: Option<Arc<AtomicBool>>,
}

impl Printing {
    pub fn new(cx: &mut Context<Pdfs>) -> Self {
        Self { printers: vec![], at: 0, open: false, which: Which::All, range: cx.new(|cx| TextInput::new("1-3, 7", cx).key_stop()), copies: 1, both_sides: false, color: true, to: None, stop: None }
    }
}

/// A page being carried to another place.
#[derive(Clone)]
struct Carried(u32, SharedString);
struct CarriedLook(SharedString);
impl Render for CarriedLook {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().ui_font().px(theme::s_12()).py(theme::s_8()).rounded(theme::r_8()).bg(theme::overlay()).shadow(theme::elev_float()).text_size(theme::fs_14()).text_color(theme::text()).child(self.0.clone())
    }
}

impl Pdfs {
    fn pick_page(&mut self, i: usize, e: &ClickEvent, cx: &mut Context<Self>) {
        let id = self.state.leaves[i].id;
        let m = e.modifiers();
        if m.control {
            if self.picked.is_empty()
                && let Some(now) = self.state.leaves.get(self.page()).map(|l| l.id).filter(|n| *n != id)
            {
                self.picked.push(now);
            }
            if let Some(at) = self.picked.iter().position(|p| *p == id) {
                self.picked.remove(at);
            } else {
                self.picked.push(id);
            }
        } else if m.shift {
            let from = self.picked.first().and_then(|p| self.leaf_at(*p)).unwrap_or_else(|| self.page());
            let first = self.state.leaves[from].id;
            self.picked = self.state.leaves[from.min(i)..=from.max(i)].iter().map(|l| l.id).collect();
            self.picked.retain(|p| *p != first);
            self.picked.insert(0, first);
        } else {
            self.picked = vec![id];
            self.go(i, cx);
        }
        cx.notify();
    }

    pub fn pages_side(&self, cx: &mut Context<Self>) -> AnyElement {
        let e = cx.entity();
        let wanted = Rc::clone(&self.small_wanted);
        let list = uniform_list("small", self.sizes.len(), move |range, _, cx| {
            if wanted.replace((range.start, range.end)) != (range.start, range.end) {
                let e = e.clone();
                cx.defer(move |cx| e.update(cx, |_, cx| cx.notify()));
            }
            let this = e.read(cx);
            let now = this.page();
            range
                .map(|i| {
                    let leaf = this.state.leaves[i];
                    let (w, h) = this.sizes[i];
                    let k = (112. / w).min(140. / h);
                    let (go, put) = (e.clone(), e.clone());
                    let on = if this.picked.is_empty() { i == now } else { this.picked.contains(&leaf.id) };
                    let label = f("Pagina {}", &[&(i + 1)]);
                    let id = leaf.id;
                    div()
                        .id(("small", leaf.id as usize))
                        .a11y_toggle(label.clone(), on)
                        .h(px(180.))
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(theme::s_4())
                        .cursor_pointer()
                        .border_t_2()
                        .border_color(gpui::rgba(0))
                        .on_click(move |c, _, cx| go.update(cx, |t, cx| t.pick_page(i, c, cx)))
                        .on_drag(Carried(id, label.into()), |c, _, _, cx| cx.new(|_| CarriedLook(c.1.clone())))
                        .drag_over::<Carried>(|s, _, _, _| s.border_color(theme::signal()))
                        .on_drop(move |c: &Carried, _, cx| {
                            let from = c.0;
                            put.update(cx, |t, cx| t.move_pages(from, id, cx));
                        })
                        .child(
                            div()
                                .w(px(w * k + 4.))
                                .h(px(h * k + 4.))
                                .bg(gpui::white())
                                .border_2()
                                .border_color(if on { theme::signal() } else { theme::line() })
                                .children(this.small.get(&leaf.id).map(|p| img(Arc::clone(&p.1)).size_full())),
                        )
                        .child(theme::type_detail(div()).child(format!("{}", i + 1)))
                })
                .collect()
        })
        .track_scroll(&self.list_scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        let bar = div()
            .flex_none()
            .p(theme::s_4())
            .flex()
            .justify_center()
            .gap(theme::s_2())
            .border_b_1()
            .border_color(theme::line())
            .child(Self::tool("left", Icon::TurnLeft, t("Întoarce la stânga"), cx, |t, _, cx| t.turn_pages(-90, cx)))
            .child(Self::tool("right", Icon::TurnRight, t("Întoarce la dreapta"), cx, |t, _, cx| t.turn_pages(90, cx)))
            .child(Self::tool("add", Icon::Plus, t("Adaugă pagini din alt PDF sau poze"), cx, Self::ask_for_pages))
            .child(Self::tool("part", Icon::External, t("Scoate paginile alese într-un PDF nou"), cx, Self::take_out))
            .child(Self::tool("drop", Icon::Trash, t("Șterge paginile alese"), cx, |t, _, cx| t.drop_pages(cx)));
        div()
            .id("pages")
            .w(px(SIDE))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(theme::line())
            .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(theme::signal_wash()))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                cx.stop_propagation();
                if this.can(cx) {
                    this.add_files(paths.paths().to_vec(), cx);
                }
            }))
            .child(bar)
            .child(list)
            .into_any_element()
    }

    fn take_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.meant();
        self.save_as(t(" - pagini"), move |to, s, a| Job::Part(to, s, a, ids), window, cx);
    }

    pub fn contents_side(&self, cx: &mut Context<Self>) -> AnyElement {
        let info = self.info.clone().unwrap_or_default();
        let e = cx.entity();
        let n = info.items.len();
        let list = uniform_list("items", n, move |range, _, _| {
            range
                .map(|i| {
                    let it = &info.items[i];
                    let (go, to) = (e.clone(), it.to.clone());
                    div()
                        .id(("item", i))
                        .a11y_button(it.title.clone())
                        .h(theme::h_ctl_md())
                        .mx(theme::s_4())
                        .pr(theme::s_8())
                        .pl(px(10. + 14. * it.deep.min(6) as f32))
                        .flex()
                        .items_center()
                        .rounded(theme::r_8())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::wash()))
                        .on_click(move |_, _, cx| {
                            if let Some(to) = &to {
                                go.update(cx, |t, cx| t.follow(to, 0, cx));
                            }
                        })
                        .child(div().min_w_0().truncate().child(it.title.clone()))
                })
                .collect()
        })
        .track_scroll(&self.items_scroll)
        .size_full();
        div().w(px(280.)).flex_none().h_full().py(theme::s_4()).border_r_1().border_color(theme::line()).child(list).into_any_element()
    }

    /// The menu behind the three dots, or where the right button was pressed.
    pub fn menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.menu {
            return None;
        }
        type Act = fn(&mut Pdfs, &mut Window, &mut Context<Pdfs>);
        let mut rows: Vec<(&'static str, Icon, &'static str, &'static str, Act)> = vec![];
        if self.menu_at.is_some() && self.ordered().is_some() {
            rows.push(("m-copy", Icon::Copy, t("Copiază"), "Ctrl+C", |p, _, cx| p.copy(cx)));
            rows.push(("m-over", Icon::Marker, t("Evidențiază"), "H", |p, w, cx| p.choose_tool(Tool::Strip(How::Over), w, cx)));
        }
        if self.menu_at.is_some() {
            rows.push(("m-find", Icon::Search, t("Caută"), "Ctrl+F", Self::start_finding));
        }
        rows.extend([
            ("m-print", Icon::Print, t("Printează"), "Ctrl+P", Self::start_printing as Act),
            ("m-saveas", Icon::Save, t("Salvează cu alt nume"), "Ctrl+Shift+S", |p, w, cx| p.save_as("", Job::Save, w, cx)),
            ("m-small", Icon::Zip, t("Fă-l mai mic, pentru e-mail"), "", |p, w, cx| p.save_as(t(" - mic"), Job::Smaller, w, cx)),
            ("m-add", Icon::Plus, t("Adaugă pagini sau poze"), "", Self::ask_for_pages),
            ("m-part", Icon::External, t("Scoate paginile într-un PDF nou"), "", Self::take_out),
            ("m-full", Icon::Fullscreen, t("Pe tot ecranul"), "F11", |_, w, _| w.toggle_fullscreen()),
            ("m-about", Icon::Info, t("Despre fișier"), "", |p, _, cx| {
                p.panel = Some(Panel::About);
                cx.notify();
            }),
        ]);
        let list = div().occlude().w(px(320.)).py(theme::s_4()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_menu()).children(rows.into_iter().map(|(id, icon, label, keys, act)| {
            let row = MenuRow::new(id, label).marks(true).icon(icon).on_click(cx.listener(move |this, _, window, cx| {
                this.menu = false;
                this.focus.focus(window, cx);
                act(this, window, cx);
                cx.notify();
            }));
            if keys.is_empty() { row } else { row.shortcut(keys) }
        }));
        let r = self.room.get();
        let place = match self.menu_at {
            Some(p) => div().absolute().left(p.x.min(r.right() - px(330.)).max(px(4.))).top(p.y.min(r.bottom() - px(300.)).max(px(4.))),
            None => div().absolute().top(theme::h_bar()).right(px(130.)),
        };
        let shut = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.menu = false;
            cx.stop_propagation();
            cx.notify();
        });
        let shut_too = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.menu = false;
            cx.notify();
        });
        Some(div().absolute().inset_0().child(div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, shut).on_mouse_down(MouseButton::Right, shut_too)).child(place.child(motion::appear(list, "menu", 0., -4.))).into_any_element())
    }

    pub fn question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Ask::Leave(next) = self.ask.clone()?;
        let go = next.clone();
        let no = Button::new("no", t("Nu salva")).key_stop().on_click(cx.listener(move |this, _, window, cx| {
            this.ask = None;
            this.saved = this.state.turn;
            match &go {
                Some(p) => this.open(p.clone(), window, cx),
                None => window.remove_window(),
            }
        }));
        let yes = Button::new("yes", t("Salvează")).key_stop().on_click(cx.listener(move |this, _, window, cx| {
            this.ask = None;
            this.after = Some(next.clone());
            this.save(window, cx);
            cx.notify();
        }));
        let e = cx.entity();
        Some(
            Dialog::new("ask", t("Salvezi ce ai schimbat?"))
                .alert(true)
                .message(t("Dacă nu salvezi, se pierde ce ai pus pe PDF."))
                .on_dismiss(move |_, _, cx| {
                    e.update(cx, |this, cx| {
                        this.ask = None;
                        cx.notify();
                    });
                })
                .buttons(DialogButtons::new(no, yes))
                .into_any_element(),
        )
    }

    pub fn panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = match self.panel? {
            Panel::Sign => self.sign_panel(window, cx),
            Panel::Print => self.print_panel(window, cx),
            Panel::About => self.about_panel(cx),
        };
        let e = cx.entity();
        Some(
            d.width(DialogWidth::Form)
                .on_dismiss(move |_, window, cx| {
                    e.update(cx, |this, cx| {
                        this.panel = None;
                        this.focus.focus(window, cx);
                        cx.notify();
                    });
                })
                .into_any_element(),
        )
    }
    fn cancel(label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new("cancel", label).key_stop().on_click(cx.listener(|this, _, window, cx| {
            this.panel = None;
            this.focus.focus(window, cx);
            cx.notify();
        }))
    }
    fn part(id: &'static str, label: &'static str, on: bool, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> AnyElement {
        segment(div().id(id).a11y_toggle(label, on).flex_1().h(theme::h_ctl_xs()).px(theme::s_12()).flex().items_center().justify_center().whitespace_nowrap().cursor_pointer(), on, theme::text_muted())
            .on_click(cx.listener(move |this, _, window, cx| {
                act(this, window, cx);
                cx.notify();
            }))
            .child(label)
            .into_any_element()
    }

    // Signing.

    fn place_sign(&mut self, s: Sign, window: &mut Window, cx: &mut Context<Self>) {
        self.placing = Some(s);
        self.tool = Tool::Sign;
        self.panel = None;
        self.focus.focus(window, cx);
        self.say(t("Apasă pe pagină, unde vrei semnătura."), cx);
    }
    fn sign(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = if self.signing.typing {
            let n = self.signing.name.read(cx).text().trim().to_owned();
            (!n.is_empty()).then_some(Sign::Name(n))
        } else {
            (!self.signing.lines.is_empty()).then(|| Sign::Lines(Arc::new(self.signing.lines.clone())))
        };
        let Some(s) = s.or_else(|| self.signing.kept.clone()) else { return };
        if let Some(text) = written(&s) {
            let _ = util::reg_set_text(HKEY_CURRENT_USER, KEY, SIGNED, &text);
        }
        self.signing.kept = Some(s.clone());
        self.signing.lines.clear();
        self.place_sign(s, window, cx);
    }

    fn sign_panel(&self, window: &Window, cx: &mut Context<Self>) -> Dialog {
        let s = &self.signing;
        let tabs = Segmented::new()
            .child(Self::part("s-draw", t("Desenează"), !s.typing, cx, |t, _, _| t.signing.typing = false))
            .child(Self::part("s-type", t("Scrie numele"), s.typing, cx, |t, window, cx| {
                t.signing.typing = true;
                t.signing.name.focus_handle(cx).focus(window, cx);
            }));
        let body = if s.typing {
            let shown = s.name.read(cx).text().to_owned();
            div()
                .flex()
                .flex_col()
                .gap(theme::s_12())
                .child(components::field(&s.name, window, cx))
                .child(div().h(px(110.)).rounded(theme::r_8()).bg(gpui::white()).flex().items_center().justify_center().overflow_hidden().font_family("Segoe Script").text_size(px(34.)).text_color(gpui::rgb(0x001f_5fd6)).child(shown))
        } else {
            // What was kept shows until something new is drawn.
            let lines = match (&s.kept, s.lines.is_empty()) {
                (Some(Sign::Lines(k)), true) => (**k).clone(),
                _ => s.lines.clone(),
            };
            let (pad, e) = (Rc::clone(&s.pad), cx.entity());
            let drawing = s.drawing;
            let within = |pad: &Rc<Cell<Bounds<Pixels>>>, p: Point<Pixels>| geom::Point::new(f64::from(f32::from(p.x - pad.get().left())), f64::from(f32::from(p.y - pad.get().top())));
            let empty = lines.is_empty();
            let on_pad = Rc::clone(&s.pad);
            div().child(
                div()
                    .id("pad")
                    .relative()
                    .h(px(170.))
                    .w_full()
                    .rounded(theme::r_8())
                    .bg(gpui::white())
                    .border_1()
                    .border_color(theme::line_strong())
                    .cursor(gpui::CursorStyle::Crosshair)
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            let p = within(&on_pad, e.position);
                            this.signing.lines.push(vec![p]);
                            this.signing.drawing = true;
                            cx.notify();
                        }),
                    )
                    .when(empty, |d| d.flex().items_center().justify_center().text_color(gpui::rgb(0x0088_8888)).child(t("Semnează aici cu mouse-ul")))
                    .child(
                        canvas(
                            {
                                let pad = Rc::clone(&pad);
                                move |b, _, _| pad.set(b)
                            },
                            move |b, (), window, _| {
                                for l in &lines {
                                    let at = |p: &geom::Point| point(b.left() + px(p.x as f32), b.top() + px(p.y as f32));
                                    let mut path = PathBuilder::stroke(px(2.4));
                                    path.move_to(at(&l[0]));
                                    if l.len() == 1 {
                                        path.line_to(at(&l[0]) + point(px(1.), px(1.)));
                                    }
                                    for (i, q) in l.iter().enumerate().skip(1) {
                                        match l.get(i + 1) {
                                            Some(n) => path.curve_to(at(&q.midpoint(*n)), at(q)),
                                            None => path.line_to(at(q)),
                                        }
                                    }
                                    if let Ok(p) = path.build() {
                                        window.paint_path(p, gpui::rgb(0x001f_5fd6));
                                    }
                                }
                                if !drawing {
                                    return;
                                }
                                let end = e.clone();
                                window.on_mouse_event(move |m: &MouseMoveEvent, phase, _, cx| {
                                    if phase == gpui::DispatchPhase::Capture {
                                        let p = within(&pad, m.position);
                                        e.update(cx, |this, cx| {
                                            if let Some(l) = this.signing.lines.last_mut() {
                                                l.push(p);
                                            }
                                            cx.notify();
                                        });
                                    }
                                });
                                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                    if phase == gpui::DispatchPhase::Capture {
                                        end.update(cx, |this, cx| {
                                            this.signing.drawing = false;
                                            cx.notify();
                                        });
                                    }
                                });
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
        };
        let clear = Button::new("clear", t("Ia-o de la capăt")).key_stop().on_click(cx.listener(|this, _, _, cx| {
            this.signing.lines.clear();
            this.signing.kept = None;
            this.signing.name.update(cx, |n, cx| n.set_text("", cx));
            util::reg_delete(HKEY_CURRENT_USER, KEY, SIGNED);
            cx.notify();
        }));
        let ok = Button::new("sign", t("Pune-o pe pagină")).key_stop().on_click(cx.listener(|this, _, window, cx| this.sign(window, cx)));
        Dialog::new("signing", t("Semnătura ta"))
            .message(t("Se ține minte pe calculatorul ăsta. E semnătura desenată, nu una electronică cu certificat."))
            .child(div().flex().flex_col().gap(theme::s_12()).child(tabs).child(body))
            .buttons(DialogButtons::new(Self::cancel(t("Renunță"), cx), ok).between(clear))
    }

    // Printing.

    pub fn start_printing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_typing(window, cx);
        self.lift(None, cx);
        if self.printing.stop.is_some() {
            self.say(t("Încă printez. Așteaptă puțin."), cx);
            return;
        }
        let was = self.printing.printers.get(self.printing.at).cloned();
        self.printing.printers = print::printers();
        self.printing.at = was.and_then(|w| self.printing.printers.iter().position(|p| *p == w)).unwrap_or(0);
        self.printing.open = false;
        self.panel = Some(Panel::Print);
        cx.notify();
    }
    /// The pages asked for, from 0.
    fn wanted_pages(&self, cx: &App) -> Option<Vec<usize>> {
        let all = self.state.leaves.len();
        match self.printing.which {
            Which::All => Some((0..all).collect()),
            Which::This => Some(vec![self.page()]),
            Which::Some => print::chosen(self.printing.range.read(cx).text(), all),
        }
    }
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.printing.printers.is_empty() {
            return;
        }
        if self.wanted_pages(cx).is_none() {
            self.say(t("Scrie paginile așa: 1-3, 7"), cx);
            return;
        }
        self.panel = None;
        self.focus.focus(window, cx);
        // Those that make files would ask with a window of Windows.
        let printer = &self.printing.printers[self.printing.at];
        let kinds: Option<&'static [comun::files::Kind]> = match printer.as_str() {
            "Microsoft Print to PDF" => Some(PDFS),
            "Microsoft XPS Document Writer" => Some(&[("XPS", &["oxps"])]),
            _ => None,
        };
        let Some(kinds) = kinds else {
            self.printing.to = None;
            return self.make_and_print(cx);
        };
        let ask = Files { title: t("Printează într-un fișier").into(), kinds, dir: self.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf), name: self.path.as_ref().map(|p| format!("{}{}", name(p), t(" - printat"))).unwrap_or_default(), ..Files::default() };
        let asked = comun::files::save(ask, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(to) = asked.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.path.as_ref() == Some(&to) {
                    this.say(t("Alege alt nume: ăsta e fișierul deschis."), cx);
                    return;
                }
                this.printing.to = Some(to);
                this.make_and_print(cx);
            });
        })
        .detach();
        cx.notify();
    }
    /// With what was put on the pages, saved or not.
    fn make_and_print(&mut self, cx: &mut Context<Self>) {
        match (&self.jobs, &self.bytes) {
            (Some(j), _) if self.dirty() => j.ask(|a| a.push(Job::Build(PRINT, self.state.clone(), self.added.clone()))),
            (_, Some(_)) => {
                if let Some(b) = self.now.clone() {
                    self.print_now(b, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }
    pub fn print_now(&mut self, bytes: Bytes, cx: &mut Context<Self>) {
        let (Some(pages), Some(printer)) = (self.wanted_pages(cx), self.printing.printers.get(self.printing.at).cloned()) else { return };
        let p = &self.printing;
        let order = Order { printer, name: self.path.as_ref().map(|p| name(p)).unwrap_or_default(), pages, copies: p.copies, both_sides: p.both_sides, color: p.color, to: p.to.clone() };
        let into_file = order.to.is_some();
        let (stop, all, password) = (Arc::new(AtomicBool::new(false)), order.pages.len(), self.password_used.clone());
        self.printing.stop = Some(Arc::clone(&stop));
        let (tell, told) = flume::unbounded::<Result<usize, String>>();
        std::thread::spawn(move || {
            let each = tell.clone();
            let done = print::print(&bytes, password.as_deref(), &order, &stop, &move |n| drop(each.send(Ok(n))));
            let _ = tell.send(done.map(|()| usize::MAX));
        });
        cx.spawn(async move |this, cx| {
            while let Ok(m) = told.recv_async().await {
                let end = !matches!(m, Ok(n) if n != usize::MAX);
                let went = this.update(cx, |this, cx| {
                    let text = match m {
                        Ok(usize::MAX) if into_file => t("Salvat.").to_owned(),
                        Ok(usize::MAX) => t("Am trimis la imprimantă.").to_owned(),
                        Ok(n) => f("Printez {} din {}…", &[&n, &all]),
                        Err(e) if e == "stopped" => t("Am oprit printarea.").to_owned(),
                        Err(_) => t("N-am putut printa. Vezi dacă imprimanta e pornită.").to_owned(),
                    };
                    if end {
                        this.printing.stop = None;
                    }
                    this.say(text, cx);
                });
                if end || went.is_err() {
                    return;
                }
            }
        })
        .detach();
    }
    /// Ends what is going to the printer; `false` when nothing is.
    pub fn stop_printing(&self) -> bool {
        self.printing.stop.as_ref().inspect(|s| s.store(true, Ordering::Relaxed)).is_some()
    }

    fn print_panel(&self, window: &Window, cx: &mut Context<Self>) -> Dialog {
        let p = &self.printing;
        let row = |label: &'static str, el: AnyElement| div().min_h(theme::h_ctl()).flex().items_center().justify_between().gap(theme::s_16()).child(div().flex_none().child(label)).child(el);
        let e = cx.entity();
        if p.printers.is_empty() {
            return Dialog::new("printing", t("Printează")).message(t("Nu e nicio imprimantă pe calculatorul ăsta.")).buttons(DialogButtons::new(Self::cancel(t("Renunță"), cx), Self::cancel(t("Bine"), cx)));
        }
        let printer = div()
            .relative()
            .w(px(280.))
            .child(dropdown::dropdown_button("printer", p.printers[p.at].clone(), None, p.open).w_full().on_click(cx.listener(|this, _, _, cx| {
                this.printing.open = !this.printing.open;
                cx.notify();
            })))
            .when(p.open, |d| {
                let options = p.printers.iter().enumerate().map(|(i, n)| {
                    DropdownOption::new(("printer", i), n.clone()).selected(i == p.at).position(i, p.printers.len()).on_click(cx.listener(move |this, _, _, cx| {
                        this.printing.at = i;
                        this.printing.open = false;
                        cx.notify();
                    }))
                });
                d.child(gpui::deferred(div().absolute().top(theme::h_ctl() + px(4.)).left_0().right_0().child(Dropdown::new("printers", p.printers.len()).label(t("Imprimanta")).scrolls(true).max_h(px(260.)).children(options))).with_priority(2))
            });
        let which = Segmented::new()
            .child(Self::part("p-all", t("Toate"), p.which == Which::All, cx, |t, _, _| t.printing.which = Which::All))
            .child(Self::part("p-this", t("Pagina asta"), p.which == Which::This, cx, |t, _, _| t.printing.which = Which::This))
            .child(Self::part("p-some", t("Alese"), p.which == Which::Some, cx, |t, window, cx| {
                t.printing.which = Which::Some;
                t.printing.range.focus_handle(cx).focus(window, cx);
            }));
        let copies = div()
            .flex()
            .items_center()
            .child(Self::word("fewer", "−".into(), t("Mai puține"), cx, |t, _, cx| {
                t.printing.copies = t.printing.copies.saturating_sub(1).max(1);
                cx.notify();
            }))
            .child(div().w(px(32.)).flex().justify_center().child(p.copies.to_string()))
            .child(Self::word("more-copies", "+".into(), t("Mai multe"), cx, |t, _, cx| {
                t.printing.copies = (t.printing.copies + 1).min(99);
                cx.notify();
            }));
        let switch = |id: &'static str, label: &'static str, on: bool, set: fn(&mut Printing, bool)| {
            let e = e.clone();
            Switch::new(id, on).label(label).key_stop().on_toggle(move |on, _, cx| {
                e.update(cx, |this, cx| {
                    set(&mut this.printing, on);
                    cx.notify();
                });
            })
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .child(row(t("Imprimanta"), printer.into_any_element()))
            .child(row(t("Paginile"), which.into_any_element()))
            .when(p.which == Which::Some, |d| d.child(row("", components::field(&p.range, window, cx).w(px(280.)).into_any_element())))
            .child(row(t("Câte bucăți"), copies.into_any_element()))
            .child(row(t("Pe ambele fețe"), switch("both", t("Pe ambele fețe"), p.both_sides, |p, on| p.both_sides = on).into_any_element()))
            .child(row(t("Color"), switch("color", t("Color"), p.color, |p, on| p.color = on).into_any_element()));
        let ok = Button::new("send", t("Printează")).key_stop().on_click(cx.listener(|this, _, window, cx| this.send(window, cx)));
        Dialog::new("printing", t("Printează")).child(body).buttons(DialogButtons::new(Self::cancel(t("Renunță"), cx), ok))
    }

    fn about_panel(&self, cx: &mut Context<Self>) -> Dialog {
        let info = self.info.clone().unwrap_or_default();
        let (w, h) = self.sizes.get(self.page()).copied().unwrap_or_default();
        let mm = |v: f32| format!("{:.0}", v / 96. * 25.4);
        let size = self.path.as_ref().and_then(|p| std::fs::metadata(p).ok()).map_or(0., |m| m.len() as f64 / 1e6);
        let mut rows: Vec<(&'static str, String)> = vec![
            (t("Titlu"), info.title.clone()),
            (t("Autor"), info.author.clone()),
            (t("Făcut cu"), info.made_with.clone()),
            (t("Pagini"), self.sizes.len().to_string()),
            (t("Mărimea paginii"), format!("{} × {} mm", mm(w), mm(h))),
            (t("Fișier"), format!("{size:.2} MB")),
            (t("Unde"), self.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()),
        ];
        if info.locked || self.password_used.is_some() {
            rows.push((t("Parolă"), t("Da").to_owned()));
        }
        if info.signed {
            rows.push((t("Semnat electronic"), t("Da. Dacă îl schimbi, semnătura nu mai e valabilă.").to_owned()));
        }
        let rows = rows.into_iter().filter(|r| !r.1.trim().is_empty()).map(|(k, v)| div().flex().gap(theme::s_16()).child(div().w(px(130.)).flex_none().text_color(theme::text_muted()).child(k)).child(div().flex_1().min_w_0().child(v)));
        let copy = Button::new("path", t("Copiază locul")).key_stop().on_click(cx.listener(|this, _, _, cx| {
            if let Some(p) = &this.path {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(p.display().to_string()));
                this.say(t("Copiat."), cx);
            }
        }));
        Dialog::new("about", t("Despre fișier")).child(div().flex().flex_col().gap(theme::s_8()).children(rows)).buttons(DialogButtons::new(copy, Self::cancel(t("Bine"), cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_is_kept_as_written() {
        let s = Sign::Lines(Arc::new(vec![vec![geom::Point::new(1.5, 2.), geom::Point::new(3., 4.)], vec![geom::Point::new(9., 9.)]]));
        let Some(Sign::Lines(back)) = written(&s).as_deref().and_then(kept) else { panic!() };
        assert_eq!((back.len(), back[0][1]), (2, geom::Point::new(3., 4.)));
        assert!(matches!(kept("n:Ștefan"), Some(Sign::Name(n)) if n == "Ștefan"));
        assert!(kept("l:").is_none() && kept("altceva").is_none());
    }
}
