//! Интерфейс на egui: сайдбар с адресной строкой и вкладками. С CEF говорит только через `Command`.

use super::engine::{Command, PageState, TabId, TabInfo, TabsView};
use super::{keys, platform};
use egui::text::{CCursorRange, LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, Popup, RectAlign, RichText, ColorImage, Event, FontData, FontId, FontInsert, Id, Key, Rect,
    ScrollArea, Sense, UiBuilder, emath, Shape, Spinner, Stroke, TextEdit, TextFormat, TextureHandle, TextureOptions,
    Vec2, pos2, vec2,
};
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const BACKGROUND: Color32 = Color32::from_rgb(30, 30, 34);

const DISABLED: Color32 = Color32::from_gray(80);
const TAB_ACTIVE: Color32 = Color32::from_gray(56);
const TAB_HOVERED: Color32 = Color32::from_gray(42);
const ICON_BUTTON_SIZE: f32 = 28.0;
const ICON_SIZE: f32 = 16.0;
const TAB_HEIGHT: f32 = 34.0;
const MENU_WIDTH: f32 = 120.0;
const SIDEBAR_WIDTH: f32 = 260.0;
const SIDEBAR_PADDING: f32 = 10.0;
const DEV_PANEL_HEIGHT: f32 = 150.0;
const HOVER_HIDE_DELAY: f64 = 0.3;
const PAGE_MARGIN: f32 = 8.0;
const PAGE_CORNER: u8 = 8;
const SEARCH_URL: &str = "https://duckduckgo.com/?q=";

#[derive(Default)]
pub struct Sidebar {
    address: String,
    focus_requested: bool,
    release_requested: bool,
    editing: bool,
    /// Адресная строка открывает новую вкладку, а не ведёт активную.
    new_tab: bool,
    icons: HashMap<TabId, TextureHandle>,
    drag: Option<TabId>,
    collapsed: bool,
    /// Свёрнутый сайдбар временно выдвинут: Ctrl+L/Ctrl+T, пока идёт ввод адреса.
    peek_address: bool,
    /// Выдвинут наведением на левый край, держится, пока мышь над ним.
    peek_hover: bool,
    left_at: Option<f64>,
    /// 0 — сайдбар закреплён, 1 — свёрнут (Ctrl+S).
    dock: Slide,
    /// 0 — свёрнутый сайдбар выдвинут, 1 — спрятан.
    peek: Slide,
    /// Где сайдбар на этом кадре: клики туда не идут странице.
    visible: Option<Rect>,
    tuning: Tuning,
    /// `--pilot-dev`: ползунки `tuning` внизу сайдбара.
    dev: bool,
}

/// Параметры анимации сайдбара; с `--pilot-dev` крутятся на лету.
#[derive(Clone, Copy)]
pub struct Tuning {
    pub slide_ms: f32,
    /// OSR, Ctrl+S: на какой доле пути (вокруг середины) снимок «до» растворяется в «после».
    /// Меньше — меньше двойного изображения, но сильнее растянут каждый снимок; 0 — резкая смена.
    pub blend: f32,
    /// OSR, Ctrl+S: на какой доле пути в конце поверх растянутого «после» проявляется оно же
    /// пиксель в пиксель на итоговом месте. Иначе растянутый текст чуть мыльный и в последнем
    /// кадре рывком становится резким. 0 — выключено.
    pub sharpen: f32,
    /// Замедление всего перехода, чтобы рассмотреть.
    pub slow_motion: f32,
}

impl Default for Tuning {
    fn default() -> Self {
        Self { slide_ms: 180.0, blend: 0.6, sharpen: 0.4, slow_motion: 1.0 }
    }
}

impl Tuning {
    fn slide_seconds(&self) -> f64 {
        f64::from(self.slide_ms * self.slow_motion) / 1000.0
    }

    /// Доля снимка «после» на доле пути `progress`.
    pub fn blend_at(&self, progress: f32) -> f32 {
        if self.blend <= 0.0 {
            return if progress >= 0.5 { 1.0 } else { 0.0 };
        }
        let t = ((progress - 0.5) / self.blend + 0.5).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Доля резкого «после» на доле пути `progress`.
    pub fn sharpen_at(&self, progress: f32) -> f32 {
        if self.sharpen <= 0.0 {
            return 0.0;
        }
        let t = ((progress - (1.0 - self.sharpen)) / self.sharpen).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Снимок «после», пришедший с опозданием, проявляется за это время, а не скачком.
    pub fn late_fade_seconds(&self) -> f32 {
        0.06 * self.slow_motion
    }
}

/// Где страница на этом кадре и куда она едет при Ctrl+S.
pub struct PageGeometry {
    pub visible: Rect,
    /// Куда страница приедет: под этот размер Chromium её и раскладывает.
    pub to: Rect,
    /// Переход Ctrl+S в OSR: пройденная доля пути, 0…1.
    pub progress: Option<f32>,
}

/// OSR: что рисовать на месте страницы.
pub struct PageLayers {
    /// Снимки снизу вверх с прозрачностью: вне перехода один живой кадр.
    pub stack: Vec<(egui::TextureId, f32)>,
    /// Конец перехода: «после» без растяжения на итоговом месте, обрезанное по странице.
    pub crisp: Option<(egui::TextureId, Rect, f32)>,
    /// Всплывающий виджет страницы (`<select>`): прямоугольник в точках от угла страницы.
    pub popup: Option<(Rect, egui::TextureId)>,
    pub cursor: Option<egui::CursorIcon>,
}

fn paint_page(ui: &egui::Ui, page: Rect, layers: &PageLayers) {
    let corner = egui::CornerRadius::same(PAGE_CORNER);
    // Снимки растягиваем по текущей ширине: так центр, левый и правый края их раскладок
    // совпадают на каждом кадре. Пока Chromium не прислал кадр нового размера, растянут прежний.
    for &(texture, alpha) in &layers.stack {
        egui::Image::from_texture(egui::load::SizedTexture::new(texture, page.size()))
            .corner_radius(corner)
            .tint(Color32::from_white_alpha((alpha * 255.0).round() as u8))
            .paint_at(ui, page);
    }
    if let Some((texture, rect, alpha)) = layers.crisp {
        let rect = emath::GuiRounding::round_to_pixels(rect, ui.pixels_per_point());
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let tint = Color32::from_white_alpha((alpha * 255.0).round() as u8);
        let shape = egui::epaint::RectShape::filled(rect, corner, tint).with_texture(texture, uv);
        ui.painter().with_clip_rect(page).add(shape);
    }
    if let Some((rect, texture)) = layers.popup {
        let rect = rect.translate(page.min.to_vec2());
        egui::Image::from_texture(egui::load::SizedTexture::new(texture, rect.size())).paint_at(ui, rect);
    }
}

/// Сайдбар поверх страницы: свой фон и тень, иначе он сольётся с ней.
fn paint_overlay_panel(ui: &egui::Ui, rect: Rect) {
    let corner = egui::CornerRadius { nw: 0, sw: 0, ne: 12, se: 12 };
    let shadow = egui::Shadow { offset: [0, 0], blur: 24, spread: 0, color: Color32::from_black_alpha(120) };
    ui.painter().add(shadow.as_shape(rect, corner));
    ui.painter().rect_filled(rect, corner, BACKGROUND);
}

/// Положение сайдбара: 0 — открыт, 1 — спрятан. Время — часы egui, в секундах.
#[derive(Default)]
struct Slide {
    from: f32,
    to: f32,
    start: f64,
    duration: f64,
}

impl Slide {
    fn at(value: f32) -> Self {
        Self { from: value, to: value, ..Default::default() }
    }

    fn progress(&self, now: f64) -> f32 {
        if self.duration <= 0.0 {
            return 1.0;
        }
        ((now - self.start) / self.duration).clamp(0.0, 1.0) as f32
    }

    fn value(&self, now: f64) -> f32 {
        emath::lerp(self.from..=self.to, emath::easing::cubic_out(self.progress(now)))
    }

    fn is_moving(&self, now: f64) -> bool {
        self.from != self.to && self.progress(now) < 1.0
    }

    fn target(&self) -> f32 {
        self.to
    }

    fn eased(&self, now: f64) -> f32 {
        emath::easing::cubic_out(self.progress(now))
    }

    /// Разворот посреди движения — от текущего положения, за пропорциональное время.
    fn set_target(&mut self, to: f32, now: f64, full_duration: f64) {
        if to == self.to {
            return;
        }
        let from = self.value(now);
        *self = Self {
            from,
            to,
            start: now,
            duration: full_duration * f64::from((to - from).abs()),
        };
    }
}

impl Sidebar {
    pub fn with_dev(dev: bool) -> Self {
        Self { dev, ..Default::default() }
    }

    pub fn tuning(&self) -> Tuning {
        self.tuning
    }

    pub fn focus_address(&mut self) {
        self.focus_requested = true;
        self.peek_address = self.collapsed;
    }

    pub fn start_new_tab(&mut self) {
        self.new_tab = true;
        self.address.clear();
        self.focus_address();
    }

    /// Клавиатура ушла странице: egui об этом не знает, отпускаем поле сами.
    pub fn release_focus(&mut self) {
        self.release_requested = true;
        self.editing = false;
        self.new_tab = false;
        self.peek_address = false;
    }

    pub fn toggle(&mut self) {
        self.collapsed = !self.collapsed;
        self.peek_address = false;
        self.peek_hover = false;
    }

    /// Без анимации: состояние из сессии при старте.
    pub fn set_collapsed(&mut self, collapsed: bool) {
        self.collapsed = collapsed;
        self.dock = Slide::at(if collapsed { 1.0 } else { 0.0 });
        self.peek = Slide::at(1.0);
    }

    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    pub fn is_animating(&self, ctx: &egui::Context) -> bool {
        self.is_moving(ctx.input(|input| input.time))
    }

    pub fn is_editing(&self) -> bool {
        self.editing
    }

    pub fn set_icon(&mut self, ctx: &egui::Context, tab: TabId, image: Option<ColorImage>) {
        match image {
            Some(image) => {
                let texture = ctx.load_texture(format!("favicon-{tab}"), image, TextureOptions::LINEAR);
                self.icons.insert(tab, texture);
            }
            None => {
                self.icons.remove(&tab);
            }
        }
    }

    /// Рисует сайдбар и возвращает область страницы в точках egui.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        view: &TabsView,
        empty_hint: bool,
        page_layers: Option<&PageLayers>,
        commands: &mut Vec<Command>,
    ) -> PageGeometry {
        ui.input_mut(|input| {
            input.events.retain(|event| {
                let Event::Key { key, pressed: true, modifiers, .. } = event else {
                    return true;
                };
                match keys::shortcut(modifiers.command, modifiers.shift, modifiers.alt, *key) {
                    Some(command) => {
                        commands.push(command);
                        false
                    }
                    None => true,
                }
            });
        });
        self.icons.retain(|id, _| view.tabs.iter().any(|tab| tab.id == *id));

        let now = ui.input(|input| input.time);
        let full = ui.max_rect();
        let overlay = page_layers.is_some();
        let edge_at = |hidden: f32| emath::lerp(full.left() + SIDEBAR_WIDTH..=full.left() + PAGE_MARGIN, hidden);
        self.track_hover(ui, full.left(), edge_at(self.sidebar_hidden(now)), now);
        let duration = self.tuning.slide_seconds();
        self.dock.set_target(if self.collapsed { 1.0 } else { 0.0 }, now, duration);
        self.peek.set_target(if self.peek_address || self.peek_hover { 0.0 } else { 1.0 }, now, duration);
        if self.is_moving(now) {
            ui.ctx().request_repaint();
        }

        // Ctrl+S двигает закрепление (`dock`), страница идёт за краем сайдбара. В OSR Chromium
        // перестраивает её один раз, сразу под итоговую ширину, а на ходу снимки «до» и «после»
        // растянуты по текущей ширине и смешаны по пройденному пути (`Shell::morph`): перестройка
        // на каждом кадре дёргает разметку (переносы строк), сколько кадров ни давай. Промежуточные
        // перестройки не успевают (первая треть пути — ~20 мс) и, запрошенные заранее, приходят
        // сжатыми — масштаб пилой. В оконном режиме снимков нет: там перестройка каждый кадр.
        // Выдвижение (`peek`: наведение, Ctrl+L) в OSR кладёт сайдбар поверх страницы, не трогая
        // её; в оконном режиме поверх страницы рисовать нельзя — она идёт за краем и тут.
        let sidebar_hidden = self.sidebar_hidden(now);
        let page_at = |hidden: f32| {
            Rect::from_min_max(
                pos2(edge_at(hidden), full.top() + PAGE_MARGIN),
                pos2(full.right() - PAGE_MARGIN, full.bottom() - PAGE_MARGIN),
            )
        };
        let page = page_at(if overlay { self.dock.value(now) } else { sidebar_hidden });
        let geometry = PageGeometry {
            visible: page,
            to: page_at(self.dock.target()),
            progress: (overlay && self.dock.is_moving(now)).then(|| self.dock.eased(now)),
        };
        if let Some(layers) = page_layers {
            paint_page(ui, page, layers);
        }

        self.visible = None;
        if sidebar_hidden < 1.0 {
            let rect = Rect::from_min_size(
                pos2(edge_at(sidebar_hidden) - SIDEBAR_WIDTH, full.top()),
                vec2(SIDEBAR_WIDTH, full.height()),
            );
            if rect.right() > page.left() {
                paint_overlay_panel(ui, rect);
            }
            self.visible = Some(rect);
            let mut sidebar = ui.new_child(UiBuilder::new().max_rect(rect.shrink(SIDEBAR_PADDING)));
            self.sidebar_contents(&mut sidebar, view, commands);
        }

        if let Some(icon) = page_layers.and_then(|layers| layers.cursor) {
            let pointer = ui.input(|input| input.pointer.hover_pos());
            if pointer.is_some_and(|pos| page.contains(pos) && !self.covers(ui.ctx(), pos)) {
                ui.ctx().set_cursor_icon(icon);
            }
        }
        if empty_hint && view.tabs.is_empty() {
            ui.painter().text(
                page.center(),
                Align2::CENTER_CENTER,
                "Нет открытых вкладок · Ctrl+T — новая",
                FontId::proportional(14.0),
                ui.visuals().weak_text_color(),
            );
        }
        geometry
    }

    fn sidebar_hidden(&self, now: f64) -> f32 {
        self.dock.value(now).min(self.peek.value(now))
    }

    fn is_moving(&self, now: f64) -> bool {
        self.dock.is_moving(now) || self.peek.is_moving(now)
    }

    /// Точка занята интерфейсом (сайдбар, меню egui), а не страницей.
    pub fn covers(&self, ctx: &egui::Context, pos: egui::Pos2) -> bool {
        self.visible.is_some_and(|rect| rect.contains(pos)) || Popup::is_any_open(ctx)
    }

    /// Наведение на левый край выдвигает свёрнутый сайдбар; уход мыши прячет с задержкой.
    fn track_hover(&mut self, ui: &egui::Ui, left: f32, sidebar_right: f32, now: f64) {
        if !self.collapsed {
            self.peek_hover = false;
            return;
        }
        let pointer = ui.input(|input| input.pointer.hover_pos());
        if !self.peek_hover && pointer.is_some_and(|pos| pos.x <= left + PAGE_MARGIN) {
            self.peek_hover = true;
        }
        if !self.peek_hover {
            return;
        }
        let busy = self.editing || self.drag.is_some() || Popup::is_any_open(ui.ctx());
        if busy || pointer.is_some_and(|pos| pos.x < sidebar_right) {
            self.left_at = None;
            return;
        }
        let left_at = *self.left_at.get_or_insert(now);
        let wait = HOVER_HIDE_DELAY - (now - left_at);
        if wait <= 0.0 {
            self.peek_hover = false;
            self.left_at = None;
        } else {
            ui.ctx().request_repaint_after_secs(wait as f32);
        }
    }

    fn sidebar_contents(&mut self, ui: &mut egui::Ui, view: &TabsView, commands: &mut Vec<Command>) {
        let empty = PageState::default();
        let page = view.active_page().unwrap_or(&empty);
        ui.horizontal(|ui| {
            if icon_button(ui, Icon::Back, page.can_go_back) {
                commands.push(Command::Back);
            }
            if icon_button(ui, Icon::Forward, page.can_go_forward) {
                commands.push(Command::Forward);
            }
            let (icon, command) = if page.loading {
                (Icon::Stop, Command::Stop)
            } else {
                (Icon::Reload, Command::Reload)
            };
            if icon_button(ui, icon, view.active.is_some()) {
                commands.push(command);
            }
        });
        ui.add_space(8.0);
        self.address_bar(ui, page, commands);
        if let Some(error) = &page.error {
            ui.add_space(8.0);
            ui.colored_label(Color32::LIGHT_RED, format!("Не загрузилось: {error}"));
        }
        ui.add_space(12.0);
        let tabs_height = ui.available_height() - if self.dev { DEV_PANEL_HEIGHT } else { 0.0 };
        ScrollArea::vertical()
            .auto_shrink(false)
            .max_height(tabs_height.max(0.0))
            .show(ui, |ui| self.tab_list(ui, view, commands));
        if self.dev {
            dev_panel(ui, &mut self.tuning);
        }
    }

    fn address_bar(&mut self, ui: &mut egui::Ui, page: &PageState, commands: &mut Vec<Command>) {
        let id = Id::unique("address");
        if !self.editing && !self.new_tab && self.address != page.url {
            self.address = page.url.clone();
        }

        let hint = if self.new_tab { "Новая вкладка: поиск или адрес" } else { "Поиск или адрес" };
        let output = TextEdit::singleline(&mut self.address)
            .id(id)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(8, 6))
            .show(ui);

        let response = &output.response;
        if std::mem::take(&mut self.release_requested) {
            response.surrender_focus();
        }
        self.editing = response.has_focus();

        if std::mem::take(&mut self.focus_requested) {
            response.request_focus();
            ui.ctx().request_repaint();
        }
        if response.gained_focus() {
            let mut state = output.state.clone();
            state
                .cursor
                .set_char_range(Some(CCursorRange::select_all(&output.galley)));
            state.store(ui.ctx(), id);
            ui.ctx().request_repaint();
        }
        if response.lost_focus() {
            self.peek_address = false;
            let new_tab = std::mem::take(&mut self.new_tab);
            let entered = ui.input(|input| input.key_pressed(Key::Enter));
            if let Some(url) = resolve_input(&self.address).filter(|_| entered) {
                commands.push(if new_tab {
                    Command::Open { url, background: false, opener: None }
                } else {
                    Command::Go(url)
                });
            }
        }
    }

    /// Закреплённые сверху, под чертой — обычные. Перетаскивание через черту закрепляет/открепляет.
    fn tab_list(&mut self, ui: &mut egui::Ui, view: &TabsView, commands: &mut Vec<Command>) {
        ui.spacing_mut().item_spacing.y = 2.0;
        if self.drag.is_some_and(|id| !view.tabs.iter().any(|tab| tab.id == id)) {
            self.drag = None;
        }
        let dragging = self.drag.is_some();
        let mut rows = Vec::new();
        for tab in view.tabs.iter().filter(|tab| tab.pinned) {
            rows.push((true, self.tab_row(ui, tab, view.active == Some(tab.id), commands)));
        }
        let has_pinned = !rows.is_empty();
        if !has_pinned && dragging {
            pin_zone(ui);
        }
        let divider = (has_pinned || dragging).then(|| {
            ui.add_space(4.0);
            let y = ui.cursor().top();
            let x = ui.max_rect().x_range();
            ui.painter()
                .hline(x.shrink(4.0), y, Stroke::new(1.0, Color32::from_gray(52)));
            ui.add_space(6.0);
            y
        });
        for tab in view.tabs.iter().filter(|tab| !tab.pinned) {
            rows.push((false, self.tab_row(ui, tab, view.active == Some(tab.id), commands)));
        }
        if new_tab_row(ui, self.new_tab) {
            commands.push(Command::NewTab);
        }
        if let Some(divider) = divider {
            self.drop_target(ui, &rows, divider, commands);
        }
    }

    fn drop_target(&mut self, ui: &egui::Ui, rows: &[(bool, Rect)], divider: f32, commands: &mut Vec<Command>) {
        let (Some(id), Some(pointer)) = (self.drag, ui.ctx().pointer_latest_pos()) else {
            return;
        };
        let pinned = pointer.y < divider;
        let section: Vec<Rect> = rows.iter().filter(|row| row.0 == pinned).map(|row| row.1).collect();
        let index = section.iter().filter(|rect| rect.center().y < pointer.y).count();
        let y = match (section.get(index), section.last()) {
            (Some(rect), _) => rect.top() - 1.0,
            (None, Some(last)) => last.bottom() + 1.0,
            (None, None) => divider - TAB_HEIGHT / 2.0 - 4.0,
        };
        let accent = ui.visuals().selection.stroke.color;
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(2.0, accent));
        if ui.input(|input| input.pointer.any_released()) {
            self.drag = None;
            commands.push(Command::Move { id, pinned, index });
        }
    }

    fn tab_row(&mut self, ui: &mut egui::Ui, tab: &TabInfo, active: bool, commands: &mut Vec<Command>) -> Rect {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), TAB_HEIGHT), Sense::click_and_drag());
        if response.drag_started() {
            self.drag = Some(tab.id);
        }
        let hovered = ui.rect_contains_pointer(rect) || self.drag == Some(tab.id);
        let fill = if active {
            TAB_ACTIVE
        } else if hovered {
            TAB_HOVERED
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 8.0, fill);

        let icon_rect = Rect::from_center_size(
            pos2(rect.left() + 10.0 + ICON_SIZE / 2.0, rect.center().y),
            Vec2::splat(ICON_SIZE),
        );
        if tab.page.loading {
            Spinner::new().size(ICON_SIZE - 2.0).paint_at(ui, icon_rect);
        } else if let Some(texture) = self.icons.get(&tab.id) {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(texture.id(), icon_rect, uv, Color32::WHITE);
        } else {
            ui.painter()
                .circle_stroke(icon_rect.center(), ICON_SIZE / 2.0 - 1.5, Stroke::new(1.2, DISABLED));
        }

        // Спящей закреплённой нечего закрывать: она и так выгружена.
        let show_close = (active || hovered) && !(tab.pinned && tab.sleeping) && self.drag.is_none();
        let close_rect = Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), Vec2::splat(22.0));
        let text_left = icon_rect.right() + 10.0;
        let text_right = if show_close { close_rect.left() - 4.0 } else { rect.right() - 10.0 };
        let visuals = ui.visuals();
        let color = if active { visuals.strong_text_color() } else { visuals.text_color() };
        let galley = ui.painter().layout_job(single_line(tab_title(&tab.page), text_right - text_left, color));
        let text_pos = pos2(text_left, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(text_pos, galley, color);

        let mut close = response.middle_clicked();
        if show_close {
            let button = ui.interact(close_rect, Id::unique(("close-tab", tab.id)), Sense::click());
            if button.hovered() {
                ui.painter().rect_filled(close_rect, 6.0, Color32::from_gray(70));
            }
            let stroke = Stroke::new(1.4, visuals.text_color());
            if tab.pinned {
                // Минус: закреплённая выгружается, а не исчезает.
                let c = close_rect.center();
                ui.painter().line_segment([c - vec2(4.0, 0.0), c + vec2(4.0, 0.0)], stroke);
            } else {
                paint_cross(ui, close_rect.center(), 4.0, stroke);
            }
            close |= button.clicked();
        }
        tab_menu(&response, tab, commands);
        if close {
            commands.push(Command::Close(Some(tab.id)));
        } else if response.clicked() {
            commands.push(Command::Select(tab.id));
        }
        rect
    }
}

fn tab_menu(response: &egui::Response, tab: &TabInfo, commands: &mut Vec<Command>) {
    // Меню влево от курсора: вправо оно уйдёт под окно страницы, egui поверх неё не рисует.
    Popup::context_menu(response)
        .align(RectAlign::BOTTOM_END)
        .width(MENU_WIDTH)
        .show(|ui| {
            let (pin_label, close_label) = if tab.pinned {
                ("Открепить", (!tab.sleeping).then_some("Выгрузить"))
            } else {
                ("Закрепить", Some("Закрыть"))
            };
            if ui.button(pin_label).clicked() {
                commands.push(Command::Pin(tab.id, !tab.pinned));
                ui.close();
            }
            if let Some(label) = close_label {
                if ui.button(label).clicked() {
                    commands.push(Command::Close(Some(tab.id)));
                    ui.close();
                }
            }
        });
}

fn dev_panel(ui: &mut egui::Ui, tuning: &mut Tuning) {
    ui.separator();
    ui.label(RichText::new("Анимация (--pilot-dev)").weak());
    ui.add(egui::Slider::new(&mut tuning.slide_ms, 60.0..=600.0).suffix(" мс").text("ход"));
    ui.add(egui::Slider::new(&mut tuning.blend, 0.0..=1.0).text("растворение"));
    ui.add(egui::Slider::new(&mut tuning.sharpen, 0.0..=0.6).text("дорезка"));
    ui.add(egui::Slider::new(&mut tuning.slow_motion, 1.0..=10.0).suffix("×").text("замедление"));
    if ui.small_button("сбросить").clicked() {
        *tuning = Tuning::default();
    }
}

fn pin_zone(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), TAB_HEIGHT), Sense::hover());
    let color = ui.visuals().weak_text_color();
    ui.painter()
        .rect_stroke(rect, 8.0, Stroke::new(1.0, Color32::from_gray(60)), egui::StrokeKind::Inside);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "Сюда — закрепить",
        FontId::proportional(13.0),
        color,
    );
}

fn new_tab_row(ui: &mut egui::Ui, pending: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), TAB_HEIGHT), Sense::click());
    if pending || response.hovered() {
        ui.painter().rect_filled(rect, 8.0, TAB_HOVERED);
    }
    let color = ui.visuals().weak_text_color();
    let center = pos2(rect.left() + 10.0 + ICON_SIZE / 2.0, rect.center().y);
    let stroke = Stroke::new(1.4, color);
    ui.painter().line_segment([center - vec2(5.0, 0.0), center + vec2(5.0, 0.0)], stroke);
    ui.painter().line_segment([center - vec2(0.0, 5.0), center + vec2(0.0, 5.0)], stroke);
    ui.painter().text(
        pos2(center.x + ICON_SIZE / 2.0 + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        "Новая вкладка",
        FontId::proportional(14.0),
        color,
    );
    response.clicked()
}

fn tab_title(page: &PageState) -> &str {
    if !page.title.is_empty() {
        &page.title
    } else if !page.url.is_empty() {
        &page.url
    } else {
        "Новая вкладка"
    }
}

fn single_line(text: &str, width: f32, color: Color32) -> LayoutJob {
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        TextFormat::simple(FontId::proportional(14.0), color),
    );
    job.wrap = TextWrapping {
        max_width: width.max(0.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    job
}

fn paint_cross(ui: &egui::Ui, center: egui::Pos2, half: f32, stroke: Stroke) {
    let painter = ui.painter();
    painter.line_segment([center + vec2(-half, -half), center + vec2(half, half)], stroke);
    painter.line_segment([center + vec2(-half, half), center + vec2(half, -half)], stroke);
}

/// Шрифты для письменностей вне встроенных (CJK, арабский, индийские…): файл читается
/// только при первой встрече такого символа, старт от этого не замедляется.
pub fn install_font_fallback(ctx: &egui::Context) {
    let loaded: Mutex<HashMap<PathBuf, Option<FontData>>> = Mutex::default();
    let provider = move |request: &egui::FallbackRequest<'_>| {
        let path = platform::fallback_font(request.cluster.chars().next()?);
        let mut loaded = loaded.lock().unwrap();
        let data = loaded
            .entry(path.clone())
            .or_insert_with(|| std::fs::read(&path).ok().map(FontData::from_owned))
            .clone()?;
        Some(FontInsert::new(&path.to_string_lossy(), data, Vec::new()))
    };
    ctx.add_font_provider(Arc::new(provider));
}

#[derive(Clone, Copy)]
enum Icon {
    Back,
    Forward,
    Reload,
    Stop,
}

/// Значки рисуем линиями: стрелок нет в шрифтах egui, а на системные полагаться нельзя.
fn icon_button(ui: &mut egui::Ui, icon: Icon, enabled: bool) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(ICON_BUTTON_SIZE, ICON_BUTTON_SIZE), sense);
    let visuals = if enabled {
        ui.style().interact(&response)
    } else {
        &ui.visuals().widgets.noninteractive
    };
    let color = if enabled { visuals.fg_stroke.color } else { DISABLED };
    if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, visuals.bg_fill);
    }

    let painter = ui.painter();
    let stroke = Stroke::new(1.6, color);
    let c = rect.center();
    let line = |from: Vec2, to: Vec2| painter.line_segment([c + from, c + to], stroke);
    match icon {
        Icon::Back | Icon::Forward => {
            let x = if matches!(icon, Icon::Back) { 1.0 } else { -1.0 };
            line(vec2(-6.0 * x, 0.0), vec2(6.0 * x, 0.0));
            line(vec2(-6.0 * x, 0.0), vec2(-1.0 * x, -5.0));
            line(vec2(-6.0 * x, 0.0), vec2(-1.0 * x, 5.0));
        }
        Icon::Stop => paint_cross(ui, c, 5.0, stroke),
        Icon::Reload => {
            let radius = 6.0;
            let points = (0..=20)
                .map(|step| {
                    let angle = (-0.35 + 1.6 * step as f32 / 20.0) * TAU;
                    c + radius * Vec2::angled(angle)
                })
                .collect();
            painter.add(Shape::line(points, stroke));
            let tip = radius * Vec2::angled(-0.35 * TAU);
            line(tip, tip + vec2(-5.0, 0.5));
            line(tip, tip + vec2(0.5, 5.0));
        }
    }
    enabled && response.clicked()
}

/// Превращает ввод в URL. Неизвестные схемы (`javascript:`, `data:`) уходят в поиск:
/// из адресной строки они выполнились бы в контексте открытой страницы.
pub fn resolve_input(input: &str) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let has_allowed_scheme = ["http://", "https://", "file://"]
        .iter()
        .any(|scheme| lower.starts_with(scheme));
    if has_allowed_scheme || lower == "about:blank" {
        return Some(text.to_owned());
    }
    if !text.contains(char::is_whitespace) {
        if let Some(scheme) = scheme_for_host(text) {
            return Some(format!("{scheme}://{text}"));
        }
    }
    Some(format!("{SEARCH_URL}{}", percent_encode(text)))
}

fn scheme_for_host(text: &str) -> Option<&'static str> {
    let authority = text.split(['/', '?', '#']).next()?;
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if port.is_some_and(|port| port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    if host.eq_ignore_ascii_case("localhost") || host.parse::<Ipv4Addr>().is_ok() {
        return Some("http");
    }
    let valid_label = |label: &str| {
        !label.is_empty() && label.chars().all(|c| c.is_alphanumeric() || c == '-')
    };
    let top_level = host.rsplit('.').next()?;
    let is_domain = host.contains('.')
        && host.split('.').all(valid_label)
        && top_level.chars().count() >= 2
        && !top_level.bytes().all(|b| b.is_ascii_digit());
    is_domain.then_some("https")
}

fn percent_encode(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, byte| {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::{Tuning, resolve_input};

    #[test]
    fn blend_window_is_centered() {
        let tuning = |blend| Tuning { blend, ..Tuning::default() };
        let narrow = tuning(0.6);
        assert_eq!(narrow.blend_at(0.0), 0.0);
        assert_eq!(narrow.blend_at(0.2), 0.0, "before the window: only «before»");
        assert_eq!(narrow.blend_at(0.5), 0.5);
        assert_eq!(narrow.blend_at(0.8), 1.0, "after the window: only «after»");
        assert!(narrow.blend_at(0.4) < narrow.blend_at(0.6));
        assert_eq!(tuning(0.0).blend_at(0.49), 0.0);
        assert_eq!(tuning(0.0).blend_at(0.5), 1.0);
        assert_eq!(tuning(1.0).blend_at(1.0), 1.0);
    }

    #[test]
    fn sharpen_only_at_the_end() {
        let tuning = Tuning { sharpen: 0.3, ..Tuning::default() };
        assert_eq!(tuning.sharpen_at(0.69), 0.0);
        assert!(tuning.sharpen_at(0.85) > 0.0 && tuning.sharpen_at(0.85) < 1.0);
        assert_eq!(tuning.sharpen_at(1.0), 1.0);
        assert_eq!(Tuning { sharpen: 0.0, ..tuning }.sharpen_at(1.0), 0.0);
    }

    fn resolved(input: &str) -> String {
        resolve_input(input).unwrap()
    }

    #[test]
    fn keeps_urls() {
        assert_eq!(resolved(" https://a.io/x "), "https://a.io/x");
        assert_eq!(resolved("about:blank"), "about:blank");
    }

    #[test]
    fn completes_hosts() {
        assert_eq!(resolved("example.com/a?b=1"), "https://example.com/a?b=1");
        assert_eq!(resolved("пример.рф"), "https://пример.рф");
        assert_eq!(resolved("localhost:3000"), "http://localhost:3000");
        assert_eq!(resolved("192.168.0.1"), "http://192.168.0.1");
    }

    #[test]
    fn searches_everything_else() {
        assert_eq!(resolved("rust book"), "https://duckduckgo.com/?q=rust%20book");
        assert_eq!(resolved("1.5"), "https://duckduckgo.com/?q=1.5");
        assert!(resolved("user@example.com").contains("?q="));
    }

    #[test]
    fn never_runs_script_schemes() {
        for input in [
            "javascript:alert(1)",
            "JavaScript:alert.call(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:x",
        ] {
            assert!(resolved(input).starts_with("https://duckduckgo.com/?q="), "{input}");
        }
    }

    #[test]
    fn ignores_blank_input() {
        assert_eq!(resolve_input("   "), None);
    }
}
