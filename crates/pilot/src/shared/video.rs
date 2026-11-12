//! Замеры страницы для переходов. Где видео — для полноэкранного режима (`Shell::Zoom`): летит
//! само видео, а не снимок страницы. Где блоки страницы до и после смены размера окна —
//! раскладка перетекает (`Shell::Morph`, `ui::FlipLayers`). Замер — скрипт в изолированном мире
//! DevTools: страница его не видит и не может подменить. Из страницы в Rust приходят только числа,
//! и те проверяются.

use super::engine::{AppEvent, TabId};
use cef::*;
use serde::Deserialize;
use winit::event_loop::EventLoopProxy;

const WORLD: &str = "pilot";
const BINDING: &str = "pilotVideo";

/// Мерить в момент запроса полноэкранного режима поздно: Chromium уже раскладывает элемент на
/// весь экран. Поэтому меряем на каждом нажатии (без него страница во весь экран не уйдёт) и при
/// уходе фокуса во фрейм (встроенный плеер), а после выхода — где видео оказалось.
/// Картинка в элементе `<video>` вписана (`object-fit: contain` по умолчанию).
const SCRIPT: &str = r#"(() => {
  const send = globalThis.pilotVideo;
  if (typeof send !== 'function' || globalThis.pilotVideoReady) return;
  globalThis.pilotVideoReady = true;
  const videos = document.getElementsByTagName('video');
  let last = '';
  const visible = (r) => {
    const w = Math.min(r.right, innerWidth) - Math.max(r.left, 0);
    const h = Math.min(r.bottom, innerHeight) - Math.max(r.top, 0);
    return w > 1 && h > 1 ? w * h : 0;
  };
  const measure = (el, video) => {
    const r = el.getBoundingClientRect();
    const area = visible(r);
    if (!area) return null;
    let { left: x, top: y, width: w, height: h } = r;
    let aspect = 0;
    if (video) {
      aspect = el.videoWidth && el.videoHeight ? el.videoWidth / el.videoHeight : w / h;
      const fit = getComputedStyle(el).objectFit;
      if (fit === 'fill' || fit === 'cover') aspect = w / h;
      else if (w / h > aspect) { x += (w - h * aspect) / 2; w = h * aspect; }
      else { y += (h - w / aspect) / 2; h = w / aspect; }
    }
    return { area, m: { x: x / innerWidth, y: y / innerHeight, w: w / innerWidth, h: h / innerHeight,
                        a: aspect, vw: innerWidth, vh: innerHeight } };
  };
  const snap = (frameFirst) => {
    if (document.fullscreenElement || document.webkitFullscreenElement) return;
    const active = document.activeElement;
    let best = frameFirst && active && active.tagName === 'IFRAME' ? measure(active, false) : null;
    if (!best) {
      for (const video of videos) {
        const found = measure(video, true);
        if (found && (!best || found.area > best.area)) best = found;
      }
    }
    const text = JSON.stringify(best ? best.m : null);
    if (text !== last) { last = text; send(text); }
  };
  const options = { capture: true, passive: true };
  // Блоки страницы для смены размера окна: текст (внешний элемент со своим текстом), картинки,
  // видео, фреймы и элементы со своим фоном, рамкой или тенью (карточки, плашки). У каждого —
  // номер ближайшего блока-предка: он рисуется поверх него. «До» запоминает элементы, «после»
  // меряет их же в новой раскладке.
  const media = new Set(['IMG', 'VIDEO', 'CANVAS', 'IFRAME', 'svg', 'PICTURE', 'EMBED', 'OBJECT']);
  const ownText = (el) => { for (const n of el.childNodes) if (n.nodeType === 3 && n.nodeValue.trim()) return true; return false; };
  const painted = (el) => {
    const s = getComputedStyle(el);
    return (s.backgroundColor !== 'rgba(0, 0, 0, 0)' && s.backgroundColor !== 'transparent') ||
      s.backgroundImage !== 'none' || s.boxShadow !== 'none' || parseFloat(s.borderTopWidth) > 0 ||
      parseFloat(s.borderLeftWidth) > 0;
  };
  const box = (el) => { const r = el.getBoundingClientRect(); return [r.left, r.top, r.width, r.height]; };
  let blocks = [];
  globalThis.pilotLayoutBefore = () => {
    const vw = innerWidth, vh = innerHeight, out = [], index = new Map();
    blocks = [];
    for (const el of document.body ? document.body.querySelectorAll('*') : []) {
      if (out.length >= 400) break;
      const [x, y, w, h] = box(el);
      if (w < 6 || h < 6 || w * h > 0.7 * vw * vh) continue;
      if (y + h < 0 || y > 1.5 * vh || x + w < 0 || x > 1.5 * vw) continue;
      let parent = -1;
      for (let up = el.parentElement; up && parent < 0; up = up.parentElement) parent = index.get(up) ?? -1;
      // Внутри текста или картинки — часть их.
      if (parent >= 0 && (out[parent][4] === 0 || media.has(blocks[parent].tagName))) continue;
      const kind = media.has(el.tagName) ? 1 : ownText(el) ? 0 : painted(el) ? 2 : -1;
      if (kind < 0) continue;
      index.set(el, out.length);
      blocks.push(el);
      out.push([x, y, w, h, kind, parent]);
    }
    return { vw, vh, b: out };
  };
  globalThis.pilotLayoutAfter = () => ({
    vw: innerWidth, vh: innerHeight, b: blocks.map((el) => (el.isConnected ? box(el) : null)),
  });
  // Звук: вкладку, где он играет, не убирают в архив. Только элементы `<video>`/`<audio>`
  // главного фрейма — Web Audio и встроенные плееры отсюда не видны.
  // Играет, но данных ещё не было ни разу (YouTube на 0:00 перезапускает плеер, пока не получит
  // вклеенную рекламу) — тишина. Получив данные (`playing`, `canplay`), элемент звучит и на
  // подкачке и перемотке по кругу (`loop`), пока не сменит источник (`emptied`).
  const fed = new WeakSet();
  let sound = false;
  const hearing = (event) => {
    const target = event && event.target;
    if (target instanceof HTMLMediaElement) {
      if (event.type === 'playing' || event.type === 'canplay') fed.add(target);
      else if (event.type === 'emptied') fed.delete(target);
    }
    let now = false;
    for (const m of document.querySelectorAll('video, audio'))
      if (!m.paused && !m.ended && !m.muted && m.volume > 0 && (fed.has(m) || m.readyState >= 3)) { now = true; break; }
    if (now !== sound) { sound = now; send(now ? 'sound:1' : 'sound:0'); }
  };
  for (const type of ['play', 'playing', 'pause', 'ended', 'volumechange', 'emptied', 'canplay'])
    addEventListener(type, hearing, options);
  // Блокировщик (`shield`): стили скрытия рекламы и классы/id элементов для общих правил.
  let hiding = null;
  globalThis.pilotHide = (css) => {
    if (!css) return;
    if (!hiding || !hiding.isConnected) {
      hiding = document.createElement('style');
      (document.head || document.documentElement).appendChild(hiding);
    }
    hiding.textContent += css;
  };
  const names = new Set();
  let fresh = { c: [], i: [] }, flushing = 0, watching = null;
  const flush = () => {
    flushing = 0;
    while (fresh.c.length || fresh.i.length) {
      const part = { c: fresh.c.splice(0, 2000), i: fresh.i.splice(0, 2000) };
      send('classes:' + JSON.stringify(part));
    }
  };
  const remember = (el) => {
    if (el.id && !names.has('#' + el.id)) { names.add('#' + el.id); fresh.i.push(el.id); }
    if (el.classList) for (const c of el.classList) if (!names.has('.' + c)) { names.add('.' + c); fresh.c.push(c); }
  };
  const scan = (node) => {
    if (node.nodeType !== 1) return;
    remember(node);
    for (const el of node.querySelectorAll('[id],[class]')) remember(el);
  };
  globalThis.pilotCollect = () => {
    if (watching) return;
    if (document.documentElement) scan(document.documentElement);
    watching = new MutationObserver((changes) => {
      for (const change of changes) {
        if (change.type === 'attributes') remember(change.target);
        else for (const node of change.addedNodes) scan(node);
      }
      if (!flushing) flushing = setTimeout(flush, 100);
    });
    watching.observe(document, { childList: true, subtree: true, attributes: true, attributeFilter: ['class', 'id'] });
    flush();
  };
  addEventListener('pointerdown', () => snap(false), options);
  addEventListener('keydown', () => snap(false), options);
  addEventListener('blur', (event) => { if (event.target === window) snap(true); }, options);
  const follow = (until) => { snap(false); if (performance.now() < until) requestAnimationFrame(() => follow(until)); };
  let timer = 0;
  const later = (ms) => { clearTimeout(timer); timer = setTimeout(() => { last = ''; snap(false); }, ms); };
  addEventListener('resize', () => { if (videos.length) later(200); }, options);
  document.addEventListener('fullscreenchange', () => {
    // После выхода сайт ещё двигает плеер: место — на каждом кадре, пока не уляжется.
    if (!document.fullscreenElement) { last = ''; const until = performance.now() + 700; follow(until); }
  }, options);
})();"#;

/// Видео в раскладке окна (не во весь экран).
#[derive(Clone, Copy, Debug)]
pub struct VideoRect {
    /// Доли области страницы, 0…1.
    pub rect: egui::Rect,
    /// Отношение сторон картинки; `None` — фрейм (встроенный плеер): растягивается на весь экран.
    pub aspect: Option<f32>,
    /// Отношение сторон области страницы при замере: другое — замер устарел.
    pub viewport: f32,
    /// Когда пришёл замер.
    pub at: std::time::Instant,
}

/// Подписка на ответы живёт, пока жива страница. Сообщения DevTools отправляет `Shell`
/// (`AppEvent::DevTools`), а не обработчик ответа CEF: тот вызывается посреди его рассылки.
pub fn attach(browser: &Browser, tab: TabId, proxy: EventLoopProxy<AppEvent>) -> Option<Registration> {
    let mut observer = Probe::new(proxy, tab, Default::default());
    browser.host()?.add_dev_tools_message_observer(Some(&mut observer))
}

const ID_FRAME_TREE: i64 = 1;
const ID_WORLD: i64 = 2;
const ID_MEDIA: i64 = 5;
const ID_PASSWORDS: i64 = 6;
/// Больше плееров на странице не считаем: список растёт от сообщений страницы.
const MAX_PLAYERS: usize = 64;

/// Что слышно о звуке вкладки. Точного «звучит / замолчала» CEF не отдаёт, собираем из трёх
/// источников (`Hearing`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heard {
    /// Chromium: вкладка зазвучала (`engine::PilotAudioHandler`). О тишине он не сообщает.
    Audible,
    /// Скрипт замера: элемент `<video>`/`<audio>` страницы играет со звуком или перестал.
    Element(bool),
    /// DevTools (`Media`): сколько плееров играет — и тех, что не стоят на странице (музыка).
    Players(usize),
}

/// Звучит ли вкладка. Плеер играет — ещё не звук (видео без звука в лентах), поэтому плееру
/// верим, только если Chromium недавно слышал вкладку.
#[derive(Debug, Default)]
pub struct Hearing {
    element: bool,
    players: usize,
    audible: bool,
    /// Когда плееры последний раз молчали все.
    idle: Option<std::time::Instant>,
}

impl Hearing {
    /// Дольше этого без плееров — услышанное раньше к новому плееру не относим.
    const MEMORY: std::time::Duration = std::time::Duration::from_secs(3);

    pub fn hear(&mut self, heard: Heard, now: std::time::Instant) {
        match heard {
            Heard::Audible => {
                self.audible = true;
                if self.players == 0 {
                    self.idle = Some(now);
                }
            }
            Heard::Element(on) => {
                self.element = on;
                // Выключили звук или остановили: что слышали раньше, уже не в счёт.
                self.audible &= on;
            }
            Heard::Players(count) => {
                if self.players == 0 && count > 0 && self.idle.is_none_or(|idle| now.duration_since(idle) > Self::MEMORY) {
                    self.audible = false;
                }
                if count == 0 {
                    self.idle = Some(now);
                }
                self.players = count;
            }
        }
    }

    pub fn sounding(&self) -> bool {
        self.element || (self.audible && self.players > 0)
    }
}
/// Выражения блокировщика: каждое со своим номером (одинаковые DevTools отклоняет), от этого вверх.
const ID_EVALUATE: i64 = 1000;
static NEXT_EVALUATE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(ID_EVALUATE);
const ID_LAYOUT_BEFORE: i64 = 20;
const ID_LAYOUT_AFTER: i64 = 21;

/// Мир скрипта в документе вкладки: в него — запросы замеров раскладки.
static CONTEXTS: std::sync::Mutex<Option<std::collections::HashMap<TabId, i64>>> = std::sync::Mutex::new(None);

fn context(tab: TabId) -> Option<i64> {
    CONTEXTS.lock().ok()?.as_ref()?.get(&tab).copied()
}

/// Блок страницы: прямоугольник в CSS-пикселях от левого верхнего угла области страницы.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub rect: egui::Rect,
    /// Картинка, видео, фрейм, фон — масштабируется с блоком; иначе текст — не растягивается.
    pub stretch: bool,
    /// Номер ближайшего блока-предка («до»): блок рисуется поверх него.
    pub parent: Option<usize>,
}

/// Раскладка страницы: размер области (CSS-пиксели) и блоки; «после» — те же блоки по номеру,
/// `None` — блок исчез.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub viewport: egui::Vec2,
    pub blocks: Vec<Option<Block>>,
}

/// Запрос замера раскладки вкладки: «до» (запоминает блоки) или «после».
pub fn layout_request(tab: TabId, after: bool) -> Option<String> {
    let (id, expression) =
        if after { (ID_LAYOUT_AFTER, "pilotLayoutAfter()") } else { (ID_LAYOUT_BEFORE, "pilotLayoutBefore()") };
    let params = serde_json::json!({ "expression": expression, "contextId": context(tab)?, "returnByValue": true });
    Some(message(id, "Runtime.evaluate", params))
}

/// Скрипты новых документов (скриптлеты блокировщика): номера отдельно от прочих (DevTools
/// принимает только 32-битные).
const ID_SCRIPTLET: i64 = 1 << 30;
static NEXT_SCRIPTLET: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(ID_SCRIPTLET);

/// Снять прежний скрипт нового документа (`old` — его номер у DevTools) и поставить `source`.
/// Ставится в главный мир и выполняется в каждом новом документе вкладки раньше его скриптов.
pub fn scriptlet_messages(old: Option<&str>, source: Option<&str>) -> Vec<String> {
    let next = || NEXT_SCRIPTLET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut messages = Vec::new();
    if let Some(identifier) = old {
        messages.push(message(next(), "Page.removeScriptToEvaluateOnNewDocument", serde_json::json!({ "identifier": identifier })));
    }
    if let Some(source) = source {
        messages.push(message(next(), "Page.enable", serde_json::json!({})));
        messages.push(message(next(), "Page.addScriptToEvaluateOnNewDocument", serde_json::json!({ "source": source })));
    }
    messages
}

/// Сообщение DevTools без ответа, который нам нужен (номера — из счёта скриптлетов).
pub fn devtools_command(method: &str, params: serde_json::Value) -> String {
    message(NEXT_SCRIPTLET.fetch_add(1, std::sync::atomic::Ordering::Relaxed), method, params)
}

/// Тема для `prefers-color-scheme` страницы; «как в системе» — снять подмену.
pub fn color_scheme_message(theme: super::settings::Theme) -> String {
    use super::settings::Theme;
    let value = match theme {
        Theme::System => "",
        Theme::Light => "light",
        Theme::Dark => "dark",
    };
    devtools_command("Emulation.setEmulatedMedia", serde_json::json!({ "features": [{ "name": "prefers-color-scheme", "value": value }] }))
}

/// Выполнить выражение в мире скрипта замера вкладки (стили блокировщика).
pub fn evaluate(tab: TabId, expression: &str) -> Option<String> {
    let params = serde_json::json!({ "expression": expression, "contextId": context(tab)? });
    let id = NEXT_EVALUATE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Some(message(id, "Runtime.evaluate", params))
}

fn parse_layout(value: &serde_json::Value) -> Option<Layout> {
    let number = |value: &serde_json::Value| value.as_f64().map(|value| value as f32).filter(|value| value.is_finite());
    let viewport = egui::vec2(number(&value["vw"])?, number(&value["vh"])?);
    if !(viewport.x >= 1.0 && viewport.y >= 1.0) {
        return None;
    }
    let list = value["b"].as_array()?;
    if list.len() > 500 {
        return None;
    }
    let limit = 4.0 * viewport.max_elem();
    let blocks = list
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let item = item.as_array()?;
            let [x, y, w, h] = [0, 1, 2, 3].map(|index| item.get(index).and_then(number));
            let (x, y, w, h) = (x?, y?, w?, h?);
            let sane = w > 0.0 && h > 0.0 && [x, y, w, h].iter().all(|value| value.abs() < limit);
            let parent = item.get(5).and_then(serde_json::Value::as_i64);
            sane.then(|| Block {
                rect: egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)),
                stretch: matches!(item.get(4).and_then(serde_json::Value::as_i64), Some(1 | 2)),
                parent: parent.and_then(|parent| usize::try_from(parent).ok()).filter(|parent| *parent < index),
            })
        })
        .collect();
    Some(Layout { viewport, blocks })
}

fn message(id: i64, method: &str, params: serde_json::Value) -> String {
    serde_json::json!({ "id": id, "method": method, "params": params }).to_string()
}

/// Скрипт — в документ главного фрейма, на каждой загрузке (`on_load_start`): главный фрейм →
/// свой мир в нём → привязка и скрипт. Не `Page.addScriptToEvaluateOnNewDocument`: первая
/// загрузка вкладки меняет процесс, сессия DevTools отключается («Render process gone») и всё
/// записанное в неё теряется. Привязка — к миру по номеру: по имени мира она ставится только с
/// `Runtime.enable`, а его сайты замечают.
pub fn setup() -> Vec<String> {
    vec![
        message(ID_FRAME_TREE, "Page.getFrameTree", serde_json::json!({})),
        // Плееры страницы (`Heard::Players`); уже играющие придут сразу.
        message(ID_MEDIA, "Media.enable", serde_json::json!({})),
    ]
}

/// Ответ DevTools → что отправить дальше.
fn next(response: &serde_json::Value) -> Option<Vec<String>> {
    let result = &response["result"];
    match response["id"].as_i64()? {
        ID_FRAME_TREE => {
            let frame = result["frameTree"]["frame"]["id"].as_str()?;
            let params = serde_json::json!({ "frameId": frame, "worldName": WORLD });
            Some(vec![message(ID_WORLD, "Page.createIsolatedWorld", params)])
        }
        ID_WORLD => {
            let context = result["executionContextId"].as_i64()?;
            Some(vec![
                message(3, "Runtime.addBinding", serde_json::json!({ "name": BINDING, "executionContextId": context })),
                message(4, "Runtime.evaluate", serde_json::json!({ "expression": SCRIPT, "contextId": context })),
                // Формы входа (`passwords`): в том же мире, через ту же привязку.
                message(ID_PASSWORDS, "Runtime.evaluate", serde_json::json!({ "expression": super::passwords::SCRIPT, "contextId": context })),
            ])
        }
        _ => None,
    }
}

wrap_dev_tools_message_observer! {
    struct Probe {
        proxy: EventLoopProxy<AppEvent>,
        tab: TabId,
        // Плееры, которые сейчас играют (номера DevTools).
        players: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Player>>>,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> i32 {
            let Some(message) = message.and_then(|message| serde_json::from_slice::<serde_json::Value>(message).ok())
            else {
                return 1;
            };
            let id = message["id"].as_i64();
            if message["method"] == "Media.playerEventsAdded" || id == Some(ID_FRAME_TREE) {
                if let Ok(mut players) = self.players.lock() {
                    let before = heard_players(&players);
                    if id.is_some() {
                        // Новый документ: плееры прежнего ушли вместе с ним.
                        players.clear();
                    } else {
                        track_players(&mut players, &message["params"]);
                    }
                    let now = heard_players(&players);
                    if now != before {
                        let _ = self.proxy.send_event(AppEvent::Sound(self.tab, Heard::Players(now)));
                    }
                }
                if id.is_none() {
                    return 1;
                }
            }
            if let Some(id @ (ID_LAYOUT_BEFORE | ID_LAYOUT_AFTER)) = id {
                if let Some(layout) = parse_layout(&message["result"]["result"]["value"]) {
                    let _ = self.proxy.send_event(AppEvent::Layout(self.tab, id == ID_LAYOUT_AFTER, layout));
                }
                return 1;
            }
            if id.is_some_and(|id| id >= ID_SCRIPTLET) {
                if !message["error"].is_null() {
                    crate::log!("devtools: tab {}: {}", self.tab, message["error"]);
                }
                if let Some(identifier) = message["result"]["identifier"].as_str() {
                    let _ = self.proxy.send_event(AppEvent::ScriptletAdded(self.tab, identifier.to_owned()));
                } else if let Some(error) = message.get("error") {
                    crate::log!("adblock: scriptlet: {error}");
                }
                return 1;
            }
            if id == Some(ID_WORLD) {
                if let (Some(context), Ok(mut contexts)) = (message["result"]["executionContextId"].as_i64(), CONTEXTS.lock()) {
                    contexts.get_or_insert_with(Default::default).insert(self.tab, context);
                }
            }
            if message["method"] == "Runtime.bindingCalled" {
                let called = BindingCalled::deserialize(&message["params"]).ok().filter(|called| called.name == BINDING);
                if let Some(signal) = called.and_then(|called| super::passwords::parse(&called.payload)) {
                    let _ = self.proxy.send_event(AppEvent::Password(self.tab, signal));
                } else if let Some(sound) = parse_sound(&message["params"]) {
                    let _ = self.proxy.send_event(AppEvent::Sound(self.tab, Heard::Element(sound)));
                } else if let Some((classes, ids)) = parse_classes(&message["params"]) {
                    let _ = self.proxy.send_event(AppEvent::Classes(self.tab, classes, ids));
                } else if let Some(video) = parse(&message["params"]) {
                    let _ = self.proxy.send_event(AppEvent::Video(self.tab, video));
                }
            } else if let Some(error) = message.get("error") {
                crate::log!("video probe: DevTools call {} failed: {error}", message["id"]);
            } else if let Some(messages) = next(&message) {
                let _ = self.proxy.send_event(AppEvent::DevTools(self.tab, messages));
                if id == Some(ID_WORLD) {
                    // После скрипта замера: он уже будет в мире, когда придут стили.
                    let _ = self.proxy.send_event(AppEvent::World(self.tab));
                }
            }
            1
        }
    }
}

#[derive(Deserialize)]
struct BindingCalled {
    name: String,
    payload: String,
}

#[derive(Deserialize)]
struct Measured {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    a: f32,
    vw: f32,
    vh: f32,
}

#[derive(Deserialize)]
struct Names {
    c: Vec<String>,
    i: Vec<String>,
}

/// Классы и id со страницы для общих правил скрытия: числом и длиной в пределах.
fn parse_classes(params: &serde_json::Value) -> Option<(Vec<String>, Vec<String>)> {
    let called = BindingCalled::deserialize(params).ok()?;
    let json = called.payload.strip_prefix("classes:").filter(|_| called.name == BINDING)?;
    if json.len() > 512 * 1024 {
        return None;
    }
    let names: Names = serde_json::from_str(json).ok()?;
    let keep = |list: Vec<String>| -> Vec<String> {
        list.into_iter().filter(|name| !name.is_empty() && name.len() <= 200).take(super::shield::MAX_NAMES).collect()
    };
    Some((keep(names.c), keep(names.i)))
}

/// События плееров DevTools: `kPlay` — играет; `kPause`, уничтожен — нет. Конец записи сам
/// ставит паузу, а зацикленная играет дальше без нового `kPlay` — `kEnded` не смотрим.
/// Плеер страницы по событиям DevTools `Media`.
#[derive(Debug, Default)]
struct Player {
    playing: bool,
    /// Свой конвейер (файл, MSE), а не поток WebRTC: тот о буфере не сообщает.
    pipeline: bool,
    /// Данных хватило хоть раз. Плеер, застрявший на 0:00 («играет», но данных не было), — не звук:
    /// так YouTube крутится, пока не получит вклеенную рекламу. Подкачка потом (и перемотка по
    /// кругу) значок не гасит.
    fed: bool,
}

impl Player {
    fn heard(&self) -> bool {
        self.playing && (!self.pipeline || self.fed)
    }
}

/// Сколько плееров сейчас может звучать.
fn heard_players(players: &std::collections::HashMap<String, Player>) -> usize {
    players.values().filter(|player| player.heard()).count()
}

fn track_players(players: &mut std::collections::HashMap<String, Player>, params: &serde_json::Value) {
    let (Some(id), Some(events)) = (params["playerId"].as_str(), params["events"].as_array()) else {
        return;
    };
    if id.len() > 64 || (!players.contains_key(id) && players.len() >= MAX_PLAYERS) {
        return;
    }
    for event in events {
        let Some(value) = event["value"].as_str().and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
        else {
            continue;
        };
        if value["event"] == "kWebMediaPlayerDestroyed" {
            players.remove(id);
            return;
        }
        let player = players.entry(id.to_owned()).or_default();
        match value["event"].as_str() {
            Some("kPlay") => player.playing = true,
            Some("kPause") => player.playing = false,
            Some("kPipelineStateChange") => player.pipeline = true,
            Some("kBufferingStateChanged") => {
                if let Some(state) = value["pipeline_buffering_state"]["state"].as_str() {
                    player.pipeline = true;
                    player.fed |= state.starts_with("BUFFERING_HAVE_ENOUGH");
                }
            }
            _ => {}
        }
    }
}

fn parse_sound(params: &serde_json::Value) -> Option<bool> {
    let called = BindingCalled::deserialize(params).ok()?;
    if called.name != BINDING {
        return None;
    }
    match called.payload.as_str() {
        "sound:1" => Some(true),
        "sound:0" => Some(false),
        _ => None,
    }
}

/// `None` — сообщение не наше или негодное; `Some(None)` — видео на странице нет.
fn parse(params: &serde_json::Value) -> Option<Option<VideoRect>> {
    let called = BindingCalled::deserialize(params).ok()?;
    if called.name != BINDING || called.payload.len() > 1024 {
        return None;
    }
    let Some(m) = serde_json::from_str::<Option<Measured>>(&called.payload).ok()? else {
        return Some(None);
    };
    let values = [m.x, m.y, m.w, m.h, m.a, m.vw, m.vh];
    if values.iter().any(|value| !value.is_finite()) || m.vw < 1.0 || m.vh < 1.0 {
        return None;
    }
    let rect = egui::Rect::from_min_size(egui::pos2(m.x, m.y), egui::vec2(m.w, m.h));
    let page = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    // Хоть частью на странице и не больше нескольких её размеров.
    if !(rect.intersects(page) && m.w > 0.0 && m.h > 0.0 && m.w < 4.0 && m.h < 4.0) {
        return None;
    }
    let aspect = (0.05..20.0).contains(&m.a).then_some(m.a);
    Some(Some(VideoRect { rect, aspect, viewport: m.vw / m.vh, at: std::time::Instant::now() }))
}

#[cfg(test)]
mod tests {
    use super::{Heard, Hearing, heard_players, track_players};
    use std::time::{Duration, Instant};

    fn heard(steps: &[(u64, Heard)]) -> bool {
        let start = Instant::now();
        let mut hearing = Hearing::default();
        for &(second, step) in steps {
            hearing.hear(step, start + Duration::from_secs(second));
        }
        hearing.sounding()
    }

    #[test]
    fn sounding_needs_a_player_and_real_sound() {
        use Heard::{Audible, Element, Players};
        assert!(heard(&[(0, Element(true))]), "an element of the page plays with sound");
        assert!(!heard(&[(0, Players(1))]), "a player alone may be silent: muted feed video");
        assert!(!heard(&[(0, Audible)]), "sound without a player we see (Web Audio, frame): unknown when it ends");
        // Музыка без элемента на странице: в любом порядке.
        assert!(heard(&[(0, Players(1)), (0, Audible)]));
        assert!(heard(&[(0, Audible), (1, Players(1))]));
        assert!(!heard(&[(0, Audible), (0, Players(1)), (9, Players(0))]), "paused");
        assert!(heard(&[(0, Audible), (0, Players(1)), (9, Players(0)), (10, Players(1))]), "resumed at once: no new word from Chromium");
        assert!(!heard(&[(0, Audible), (9, Players(1))]), "a beep long ago does not vouch for a new player");
        assert!(!heard(&[(0, Audible), (0, Players(1)), (5, Players(0)), (60, Players(1))]));
        // Звук выключили на странице: плеер играет дальше, но молча.
        assert!(!heard(&[(0, Players(1)), (0, Audible), (0, Element(true)), (5, Element(false))]));
        assert!(heard(&[(0, Players(1)), (0, Audible), (0, Element(true)), (5, Element(false)), (6, Element(true))]));
    }

    #[test]
    fn players_from_devtools_events() {
        let mut players = std::collections::HashMap::new();
        let mut events = |player: &str, names: &[&str]| {
            let events: Vec<_> = names
                .iter()
                .map(|name| {
                    let value = match *name {
                        "enough" | "nothing" => serde_json::json!({ "event": "kBufferingStateChanged",
                            "pipeline_buffering_state": { "state": if *name == "enough" { "BUFFERING_HAVE_ENOUGH" } else { "BUFFERING_HAVE_NOTHING (DEMUXER_UNDERFLOW)" } } }),
                        name => serde_json::json!({ "event": name }),
                    };
                    serde_json::json!({ "timestamp": 1.0, "value": value.to_string() })
                })
                .collect();
            track_players(&mut players, &serde_json::json!({ "playerId": player, "events": events }));
            heard_players(&players)
        };
        assert_eq!(events("a", &["kLoad", "kPlay"]), 1);
        assert_eq!(events("b", &["kPlay"]), 2, "a stream (WebRTC) says nothing about buffering");
        assert_eq!(events("a", &["kEnded", "kSeek"]), 2, "a looped record plays on");
        assert_eq!(events("a", &["kEnded", "kPause"]), 1);
        assert_eq!(events("b", &["kWebMediaPlayerDestroyed"]), 0);
        assert_eq!(events("c", &["kPlay", "kPause", "kPlay"]), 1);
        // Конвейер: играет, только когда данных хватает.
        assert_eq!(events("d", &["kPipelineStateChange", "kPlay"]), 1, "stuck at 0:00 waiting for data");
        assert_eq!(events("d", &["enough"]), 2);
        assert_eq!(events("d", &["nothing", "kSeek"]), 2, "a loop or a rebuffer is no silence");
        assert_eq!(events("e", &["kPlay", "nothing"]), 2);
    }
}
