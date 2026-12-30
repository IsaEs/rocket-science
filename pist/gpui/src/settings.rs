//! Ayarlar penceresi: pist.toml formu, dosya (çok satırlı) görünümü ve `.vmoptions` düzenleyicisi
//! (`ui/app.js` ile aynı akış). Değerleri dosyaya işleme ve okuma `pist::ui_api` çekirdeğindedir.
use crate::text_area::{TextArea, TextAreaEvent};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::Palette;

type PickFn = Rc<dyn Fn(&mut PistApp, String, &mut Context<PistApp>)>;
use crate::ui::{PistApp, pill};
use crate::vm::{self, Kind};
use gpui::{
    AnyElement, Context, Entity, FontWeight, SharedString, Subscription, Window, div, prelude::*,
    px,
};
use pist::ui_api::{self, SettingsDocument};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind2 {
    Text,
    Number,
    Env,
}

type Field = (&'static str, &'static str, &'static str, Kind2);

const GENERAL: &[Field] = &[
    (
        "workspace",
        "Çalışma klasörü",
        "Feature worktree'leri <workspace>/.worktrees altında aranır ve açılır.",
        Kind2::Text,
    ),
    (
        "repos",
        "Repo klasörü",
        "Ana klonların klasörü. Boşsa <workspace>/repos. Repoları tara buraya bakar.",
        Kind2::Text,
    ),
    (
        "java",
        "Java",
        "Servisleri çalıştıran ve build eden java. Boşsa PATH'teki java.",
        Kind2::Text,
    ),
    (
        "maven_repo",
        "Maven deposu",
        "Ortak Maven deposu. Boşsa ~/.m2/repository.",
        Kind2::Text,
    ),
];
const WORKTREE: &[Field] = &[
    (
        "base",
        "Base",
        "Yeni branch'in çıkacağı yer, ör. origin/develop. Boşsa origin/HEAD.",
        Kind2::Text,
    ),
    (
        "branch",
        "Branch adı",
        "{profile} profil adıyla değişir. Boşsa feature/{profile}. Adında profil geçen branch varsa o kullanılır.",
        Kind2::Text,
    ),
];
const VERSIONS: &[Field] = &[(
    "prefix",
    "Önek",
    "Canlı sürümler listesinde yalnız bununla başlayan tag ve branch'ler, ör. release/*.",
    Kind2::Text,
)];
const SERVICE: &[Field] = &[
    (
        "port",
        "Port",
        "Servisin portu; iki servis aynı portu kullanamaz.",
        Kind2::Number,
    ),
    (
        "repo",
        "Repo",
        "Klasör adı servis adından farklıysa ana klonun yolu.",
        Kind2::Text,
    ),
    (
        "build",
        "Build komutu",
        "Boşsa mvn -q -DskipTests package. run varsa yalnız node_modules yokken çalışır.",
        Kind2::Text,
    ),
    (
        "jar_dir",
        "Jar klasörü",
        "Jar'ın oluştuğu klasör (repoya göre). Boşsa target.",
        Kind2::Text,
    ),
    (
        "java",
        "Java",
        "Bu servise özel java; build de bu JDK ile yapılır.",
        Kind2::Text,
    ),
    (
        "run",
        "Çalıştırma komutu",
        "Yazılırsa servis jar değildir (ör. frontend). {port} kullanılabilir.",
        Kind2::Text,
    ),
    (
        "base",
        "Worktree base",
        "Bu reponun worktree base'i; genel ayarı ezer.",
        Kind2::Text,
    ),
    (
        "vmoptions",
        "vmoptions dosyası",
        "~/.pist'e göre. Boşsa vm/<servis>.vmoptions.",
        Kind2::Text,
    ),
    (
        "env",
        "Ortam değişkenleri",
        "Satır başına AD=değer. {port} servisin portuyla değişir.",
        Kind2::Env,
    ),
];
const LIB: &[Field] = &[
    (
        "repo",
        "Repo",
        "Ana klonun yolu. Boşsa <repos>/<ad>.",
        Kind2::Text,
    ),
    (
        "build",
        "Build komutu",
        "Boşsa mvn -q -DskipTests install.",
        Kind2::Text,
    ),
    (
        "base",
        "Worktree base",
        "Bu reponun worktree base'i; genel ayarı ezer.",
        Kind2::Text,
    ),
];

pub struct SettingsState {
    pub target: String,
    pub doc: Option<SettingsDocument>,
    pub file_text: String,
    pub form_view: bool,
    pub dirty: bool,
    pub busy: bool,
    pub result: String,
    pub area: Entity<TextArea>,
    pub form: Option<Value>,
    pub vm: Option<vm::Model>,
    pub fields: HashMap<String, Entity<TextInput>>,
    pub env_areas: HashMap<String, Entity<TextArea>>,
    pub open_boxes: HashSet<String>,
    pub new_service: Entity<TextInput>,
    pub new_lib: Entity<TextInput>,
    pub select_open: Option<String>,
    pub new_vm_kind: Kind,
    pub subs: Vec<Subscription>,
    pub closing_armed: bool,
}

fn set_value(object: &mut Map<String, Value>, key: &str, value: Value) {
    let empty = match &value {
        Value::String(s) => s.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::Null => true,
        _ => false,
    };
    if empty {
        object.remove(key);
    } else {
        object.insert(key.to_owned(), value);
    }
}

/// `path`: ["services","shop","port"] — nesnenin içindeki haritaya iner (yoksa oluşturur).
fn object_at<'a>(root: &'a mut Value, path: &[String]) -> &'a mut Map<String, Value> {
    let mut cur = root;
    for p in path {
        if !cur.is_object() {
            *cur = json!({});
        }
        cur = cur
            .as_object_mut()
            .unwrap()
            .entry(p.clone())
            .or_insert_with(|| json!({}));
    }
    if !cur.is_object() {
        *cur = json!({});
    }
    cur.as_object_mut().unwrap()
}

fn text_of(object: Option<&Value>, key: &str) -> String {
    match object.and_then(|o| o.get(key)) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

impl SettingsState {
    pub fn new(cx: &mut Context<PistApp>) -> Self {
        SettingsState {
            target: String::new(),
            doc: None,
            file_text: String::new(),
            form_view: true,
            dirty: false,
            busy: false,
            result: String::new(),
            area: cx.new(|cx| TextArea::new(cx, true)),
            form: None,
            vm: None,
            fields: HashMap::new(),
            env_areas: HashMap::new(),
            open_boxes: HashSet::new(),
            new_service: cx.new(|cx| TextInput::new(cx, "shopping", "Yeni Servisler")),
            new_lib: cx.new(|cx| TextInput::new(cx, "integration", "Yeni Kütüphaneler")),
            select_open: None,
            new_vm_kind: Kind::Property,
            subs: Vec::new(),
            closing_armed: false,
        }
    }
}

fn pref_path() -> Option<std::path::PathBuf> {
    pist::config::home().ok().map(|h| h.join("ui-gpui.json"))
}

pub fn load_pref(key: &str) -> Option<Value> {
    pref_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get(key).cloned())
}

pub fn prefers_form(vmoptions: bool) -> bool {
    let key = if vmoptions {
        "vmoptionsView"
    } else {
        "settingsView"
    };
    pref_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get(key).and_then(Value::as_str).map(|s| s != "file"))
        .unwrap_or(true)
}

pub fn save_pref(key: &str, value: Value) {
    let Some(path) = pref_path() else { return };
    let mut v = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or_else(|| json!({}));
    if let Some(o) = v.as_object_mut() {
        o.insert(key.to_owned(), value);
    }
    let _ = std::fs::write(path, v.to_string());
}

impl PistApp {
    fn st(&mut self) -> &mut SettingsState {
        &mut self.settings
    }

    fn mark_dirty(&mut self, cx: &mut Context<Self>) {
        if !self.settings.dirty {
            self.settings.dirty = true;
            self.settings.result = "Kaydedilmemiş değişiklikler".into();
        }
        self.settings.closing_armed = false;
        cx.notify();
    }

    fn current_file(&self, cx: &gpui::App) -> String {
        vm::raw_edit(
            &self.settings.file_text,
            &self.settings.area.read(cx).text(),
        )
    }

    fn set_file(&mut self, text: String, cx: &mut Context<Self>) {
        self.settings.file_text = text.clone();
        self.settings.area.update(cx, |a, cx| a.set_text(&text, cx));
    }

    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.dialog = crate::dialogs::Dialog::Settings;
        self.settings.closing_armed = false;
        if self.settings.subs.is_empty() {
            let area = self.settings.area.clone();
            let s1 = cx.subscribe(&area, |this, _, _: &TextAreaEvent, cx| this.mark_dirty(cx));
            let ns = self.settings.new_service.clone();
            let s2 = cx.subscribe(&ns, |this, input, e: &TextInputEvent, cx| {
                if matches!(e, TextInputEvent::Submit) {
                    this.add_entry("services", input.clone(), cx);
                }
            });
            let nl = self.settings.new_lib.clone();
            let s3 = cx.subscribe(&nl, |this, input, e: &TextInputEvent, cx| {
                if matches!(e, TextInputEvent::Submit) {
                    this.add_entry("libs", input.clone(), cx);
                }
            });
            self.settings.subs.extend([s1, s2, s3]);
        }
        self.settings.target.clear();
        self.load_file(cx);
        cx.notify();
    }

    pub(crate) fn close_settings(&mut self, cx: &mut Context<Self>) -> bool {
        if self.settings.busy {
            return false;
        }
        if self.settings.dirty && !self.settings.closing_armed {
            self.settings.closing_armed = true;
            self.settings.result =
                "Kaydedilmemiş ayar değişiklikleri var. Kaydetmeden devam etmek için tekrar bas."
                    .into();
            cx.notify();
            return false;
        }
        self.settings.dirty = false;
        self.settings.closing_armed = false;
        true
    }

    pub(crate) fn load_file(&mut self, cx: &mut Context<Self>) {
        let target = self.settings.target.clone();
        let s = self.st();
        s.doc = None;
        s.dirty = false;
        s.vm = None;
        s.form = None;
        s.fields.clear();
        s.env_areas.clear();
        s.result.clear();
        s.busy = true;
        s.closing_armed = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let t = target.clone();
            let result = cx
                .background_executor()
                .spawn(async move { ui_api::read_settings(t) })
                .await;
            let _ = this.update(cx, |t, cx| {
                match result {
                    Ok(doc) => {
                        let text = doc.content.clone();
                        t.settings.doc = Some(doc);
                        t.set_file(text, cx);
                    }
                    Err(e) => {
                        t.set_file(String::new(), cx);
                        t.settings.result = e;
                    }
                }
                t.show_view(cx);
            });
        })
        .detach();
    }

    /// Doküman yüklendikten veya görünüm değiştikten sonra: form/vm modelini kurar.
    fn show_view(&mut self, cx: &mut Context<Self>) {
        let has = self.settings.doc.is_some();
        let vmopt = !self.settings.target.is_empty();
        self.settings.form_view = has && prefers_form(vmopt);
        self.settings.vm = None;
        self.settings.form = None;
        let disable = !has;
        self.settings
            .area
            .update(cx, |a, cx| a.set_disabled(disable, cx));
        if !self.settings.form_view {
            self.settings.busy = false;
            cx.notify();
            return;
        }
        let content = self.current_file(cx);
        if vmopt {
            self.settings.vm = Some(vm::parse(&content));
            self.settings.fields.clear();
            self.settings.busy = false;
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ui_api::settings_values(content) })
                .await;
            let _ = this.update(cx, |t, cx| {
                match result {
                    Ok(v) => {
                        t.settings.form = Some(v);
                        t.settings.fields.clear();
                        t.settings.env_areas.clear();
                    }
                    Err(e) => {
                        // Dosya bozuksa önce dosyada düzeltilsin.
                        save_pref("settingsView", json!("file"));
                        t.settings.form_view = false;
                        t.settings.result = format!("{e} · Dosya görünümünde düzelt.");
                    }
                }
                t.settings.busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Formdaki değerleri dosya metnine işler, ardından `then` çalışır.
    fn form_to_file(
        &mut self,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut PistApp, &mut Context<PistApp>) + 'static,
    ) {
        if let Some(model) = self.settings.vm.clone() {
            match vm::render(&model) {
                Ok(text) => {
                    self.set_file(text, cx);
                    then(self, cx);
                }
                Err(e) => {
                    self.settings.result = e;
                    self.settings.busy = false;
                    cx.notify();
                }
            }
            return;
        }
        let Some(mut values) = self.settings.form.clone() else {
            let text = self.current_file(cx);
            self.set_file(text, cx);
            then(self, cx);
            return;
        };
        if let Some(o) = values.as_object_mut() {
            for key in ["worktree", "versions", "services", "libs"] {
                if let Some(v) = o.get(key).cloned() {
                    set_value(o, key, v);
                }
            }
        }
        let content = self.current_file(cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ui_api::settings_apply(content, values) })
                .await;
            let _ = this.update(cx, |t, cx| match result {
                Ok(text) => {
                    t.set_file(text, cx);
                    then(t, cx);
                }
                Err(e) => {
                    t.settings.result = e;
                    t.settings.busy = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn switch_view(&mut self, form: bool, cx: &mut Context<Self>) {
        if self.settings.busy || self.settings.doc.is_none() || self.settings.form_view == form {
            return;
        }
        self.settings.busy = true;
        cx.notify();
        let key = if self.settings.target.is_empty() {
            "settingsView"
        } else {
            "vmoptionsView"
        };
        self.form_to_file(cx, move |t, cx| {
            save_pref(key, json!(if form { "form" } else { "file" }));
            t.show_view(cx);
        });
    }

    pub(crate) fn save_settings(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = &self.settings.doc else {
            return;
        };
        if self.settings.busy {
            return;
        }
        let revision = doc.revision.clone();
        self.settings.busy = true;
        self.settings.result.clear();
        cx.notify();
        self.form_to_file(cx, move |t, cx| {
            let content = t.current_file(cx);
            let target = t.settings.target.clone();
            let tg = target.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { ui_api::save_settings(tg, content, revision) })
                    .await;
                let _ = this.update(cx, |t, cx| {
                    match result {
                        Ok(doc) => {
                            let text = doc.content.clone();
                            t.settings.doc = Some(doc);
                            t.set_file(text, cx);
                            t.settings.dirty = false;
                            t.settings.result = if target.is_empty() {
                                "Kaydedildi".into()
                            } else {
                                "Kaydedildi · Sonraki başlatmada etkin".into()
                            };
                            t.rendered.clear();
                            t.refresh(cx);
                        }
                        Err(e) => t.settings.result = e,
                    }
                    t.settings.busy = false;
                    cx.notify();
                });
            })
            .detach();
        });
    }

    pub(crate) fn scan_repos(&mut self, cx: &mut Context<Self>) {
        if self.settings.busy || self.settings.doc.is_none() || !self.settings.target.is_empty() {
            return;
        }
        self.settings.busy = true;
        cx.notify();
        self.form_to_file(cx, |t, cx| {
            let content = t.current_file(cx);
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { ui_api::scan_repos(content) })
                    .await;
                let _ = this.update(cx, |t, cx| {
                    match result {
                        Ok(next) if !next.is_empty() => {
                            t.set_file(next, cx);
                            t.settings.dirty = true;
                            t.settings.result =
                                "Eklendi. Portları kontrol edip Kaydet'e bas.".into();
                            if t.settings.form_view {
                                t.show_view(cx);
                                return;
                            }
                        }
                        Ok(_) => t.settings.result = "Yeni repo bulunamadı.".into(),
                        Err(e) => t.settings.result = e,
                    }
                    t.settings.busy = false;
                    cx.notify();
                });
            })
            .detach();
        });
    }

    fn add_entry(&mut self, kind: &'static str, input: Entity<TextInput>, cx: &mut Context<Self>) {
        let id = input.read(cx).text().trim().to_owned();
        let valid = !id.is_empty()
            && id
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
        if !valid {
            self.settings.result = "Ad: harf, rakam, - _ .".into();
            cx.notify();
            return;
        }
        if let Some(form) = self.settings.form.as_mut() {
            let group = object_at(form, &[kind.to_owned()]);
            group.entry(id.clone()).or_insert_with(|| {
                if kind == "services" {
                    json!({"port": 8080})
                } else {
                    json!({})
                }
            });
        }
        let prefix = format!("{kind}\u{1f}{id}");
        self.settings.fields.retain(|k, _| !k.starts_with(&prefix));
        self.settings
            .env_areas
            .retain(|k, _| !k.starts_with(&prefix));
        self.settings.open_boxes.insert(format!("{kind}.{id}"));
        self.mark_dirty(cx);
    }

    fn remove_entry(&mut self, kind: &str, name: &str, cx: &mut Context<Self>) {
        if let Some(Value::Object(g)) = self.settings.form.as_mut().and_then(|f| f.get_mut(kind)) {
            g.remove(name);
        }
        self.mark_dirty(cx);
    }

    // ---- girdi varlıkları ----
    fn text_field(
        &mut self,
        path: Vec<String>,
        number: bool,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let key = path.join("\u{1f}");
        if let Some(e) = self.settings.fields.get(&key) {
            return e.clone();
        }
        let (parent, leaf) = path.split_at(path.len() - 1);
        let initial = text_of(
            self.settings
                .form
                .as_ref()
                .and_then(|f| parent.iter().try_fold(f, |v, k| v.get(k))),
            &leaf[0],
        );
        let input = cx.new(|cx| TextInput::new(cx, "", &key));
        input.update(cx, |i, _| i.set_initial(&initial));
        let p = path.clone();
        let sub = cx.subscribe(&input, move |this, input, e: &TextInputEvent, cx| {
            if !matches!(e, TextInputEvent::Changed) {
                return;
            }
            let value = input.read(cx).text().to_owned();
            if let Some(form) = this.settings.form.as_mut() {
                let (parent, leaf) = p.split_at(p.len() - 1);
                let obj = object_at(form, parent);
                let v = if number && !value.is_empty() {
                    value
                        .parse::<u64>()
                        .map(Value::from)
                        .unwrap_or(Value::String(value))
                } else {
                    Value::String(value)
                };
                set_value(obj, &leaf[0], v);
            }
            this.mark_dirty(cx);
        });
        self.settings.subs.push(sub);
        self.settings.fields.insert(key, input.clone());
        input
    }

    fn env_area(&mut self, path: Vec<String>, cx: &mut Context<Self>) -> Entity<TextArea> {
        let key = path.join("\u{1f}");
        if let Some(e) = self.settings.env_areas.get(&key) {
            return e.clone();
        }
        let (parent, leaf) = path.split_at(path.len() - 1);
        let env = self
            .settings
            .form
            .as_ref()
            .and_then(|f| parent.iter().try_fold(f, |v, k| v.get(k)))
            .and_then(|o| o.get(&leaf[0]))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let text = env
            .iter()
            .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or("")))
            .collect::<Vec<_>>()
            .join("\n");
        let area = cx.new(|cx| TextArea::new(cx, true));
        area.update(cx, |a, cx| a.set_text(&text, cx));
        let p = path.clone();
        let sub = cx.subscribe(&area, move |this, area, _: &TextAreaEvent, cx| {
            let text = area.read(cx).text();
            let mut env = Map::new();
            for line in text.lines() {
                if let Some(at) = line.find('=').filter(|a| *a > 0) {
                    env.insert(
                        line[..at].trim().to_owned(),
                        Value::String(line[at + 1..].trim().to_owned()),
                    );
                }
            }
            if let Some(form) = this.settings.form.as_mut() {
                let (parent, leaf) = p.split_at(p.len() - 1);
                set_value(object_at(form, parent), &leaf[0], Value::Object(env));
            }
            this.mark_dirty(cx);
        });
        self.settings.subs.push(sub);
        self.settings.env_areas.insert(key, area.clone());
        area
    }

    fn field_view(
        &mut self,
        def: &Field,
        base: &[String],
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, label, help, kind) = *def;
        let mut path = base.to_vec();
        path.push(key.to_owned());
        let shown = path.join(".");
        let control: AnyElement = match kind {
            Kind2::Env => {
                let a = self.env_area(path, cx);
                div()
                    .w(px(520.))
                    .max_w_full()
                    .h(px(64.))
                    .child(a)
                    .into_any_element()
            }
            _ => {
                let i = self.text_field(path, kind == Kind2::Number, cx);
                div().w(px(520.)).max_w_full().child(i).into_any_element()
            }
        };
        div()
            .px(px(8.))
            .pt(px(7.))
            .pb(px(9.))
            .rounded(px(6.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .min_h(px(20.33))
                    .flex()
                    .gap(px(6.))
                    .child(label)
                    .child(
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .font_family(crate::ui::MONO)
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(shown),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .mt(px(2.))
                    .mb(px(5.))
                    .child(help),
            )
            .child(control)
            .into_any_element()
    }

    fn heading(&self, text: &str, p: &Palette) -> AnyElement {
        div()
            .mt(px(14.))
            .mb(px(4.))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.muted)
            .child(text.to_uppercase())
            .into_any_element()
    }

    fn entries_view(
        &mut self,
        kind: &'static str,
        title: &str,
        defs: &'static [Field],
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = vec![self.heading(title, p)];
        let names: Vec<String> = self
            .settings
            .form
            .as_ref()
            .and_then(|f| f.get(kind))
            .and_then(Value::as_object)
            .map(|o| {
                let mut v: Vec<String> = o.keys().cloned().collect();
                v.sort();
                v
            })
            .unwrap_or_default();
        for name in names {
            let box_key = format!("{kind}.{name}");
            let open = self.settings.open_boxes.contains(&box_key);
            let port = if kind == "services" {
                self.settings
                    .form
                    .as_ref()
                    .and_then(|f| f.get(kind))
                    .and_then(|g| g.get(&name))
                    .and_then(|s| s.get("port"))
                    .and_then(Value::as_u64)
                    .map(|p| format!(":{p}"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let (k1, n1) = (box_key.clone(), name.clone());
            let remove = div()
                .id(SharedString::from(format!("rm:{box_key}")))
                .px(px(10.))
                .text_color(p.bad)
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                .child("Kaldır")
                .on_click(cx.listener(move |this, _, _, cx| this.remove_entry(kind, &n1, cx)));
            let mut details = div()
                .border_1()
                .border_color(p.line)
                .rounded(px(8.))
                .mb(px(6.))
                .px(px(8.))
                .py(px(2.))
                .child(
                    div()
                        .id(SharedString::from(format!("sum:{box_key}")))
                        .flex()
                        .gap(px(8.))
                        .items_center()
                        .py(px(5.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                        .child(
                            div()
                                .text_color(p.muted)
                                .child(if open { "▾" } else { "▸" }),
                        )
                        .child(format!("{name} {port}"))
                        .child(div().flex_1())
                        .child(remove)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.settings.open_boxes.remove(&k1) {
                                this.settings.open_boxes.insert(k1.clone());
                            }
                            cx.notify();
                        })),
                );
            if open {
                let base = vec![kind.to_owned(), name.clone()];
                for def in defs {
                    details = details.child(self.field_view(def, &base, p, cx));
                }
            }
            out.push(details.into_any_element());
        }
        let input = if kind == "services" {
            self.settings.new_service.clone()
        } else {
            self.settings.new_lib.clone()
        };
        let i2 = input.clone();
        out.push(
            div()
                .flex()
                .gap(px(6.))
                .my(px(6.))
                .child(div().w(px(240.)).child(input))
                .child(pill(p, "Ekle").on_click(
                    cx.listener(move |this, _, _, cx| this.add_entry(kind, i2.clone(), cx)),
                ))
                .into_any_element(),
        );
        out
    }

    fn form_view(&mut self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(self.heading("Genel", p));
        for def in GENERAL {
            children.push(self.field_view(def, &[], p, cx));
        }
        children.push(self.heading("Worktree", p));
        for def in WORKTREE {
            children.push(self.field_view(def, &["worktree".to_owned()], p, cx));
        }
        children.push(self.heading("Canlı sürümler", p));
        for def in VERSIONS {
            children.push(self.field_view(def, &["versions".to_owned()], p, cx));
        }
        // Sıralama: boş / newest / oldest.
        let sort_cur = self
            .settings
            .form
            .as_ref()
            .and_then(|f| f.get("versions"))
            .and_then(|v| v.get("sort"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        children.push(
            div()
                .px(px(8.))
                .py(px(7.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Sıralama"))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .mb(px(5.))
                        .child("Yeniden eskiye veya eskiden yeniye."),
                )
                .child(div().w(px(240.)).child(self.dropdown(
                    "sort",
                    vec![
                        (String::new(), "varsayılan".into()),
                        ("newest".into(), "newest".into()),
                        ("oldest".into(), "oldest".into()),
                    ],
                    &sort_cur,
                    p,
                    cx,
                    Rc::new(|t, v, cx| {
                        if let Some(f) = t.settings.form.as_mut() {
                            set_value(
                                object_at(f, &["versions".to_owned()]),
                                "sort",
                                Value::String(v),
                            );
                        }
                        t.mark_dirty(cx);
                    }),
                )))
                .into_any_element(),
        );
        children.extend(self.entries_view("services", "Servisler", SERVICE, p, cx));
        children.extend(self.entries_view("libs", "Kütüphaneler", LIB, p, cx));
        let scrolls = f32::from(self.form_scroll.max_offset().y) > 1.0;
        div()
            .relative()
            .h(px(420.))
            .mt(px(8.))
            .child(
                div()
                    .id("settings-form")
                    .size_full()
                    .track_scroll(&self.form_scroll)
                    .overflow_y_scroll()
                    .pr(px(if scrolls { 21. } else { 6. }))
                    .children(children),
            )
            .children(self.scrollbar(crate::ui::Sb::Form, p, cx))
            .into_any_element()
    }

    fn vm_view(&mut self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(model) = self.settings.vm.clone() else {
            return div().into_any_element();
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(self.heading("JVM seçenekleri", p));
        rows.push(div().text_size(px(12.)).text_color(p.muted).mb(px(6.)).child("Her satır tek JVM argümanıdır. Sıra, yinelenen seçenekler, tırnaklar ve yorumlar korunur. Yorumları Dosya görünümünde değiştirin. Kaydedilen seçenekler sonraki başlatmada etkinleşir; -Xmx yazılmazsa Pist 512m kullanır.").into_any_element());
        for (i, row) in model.rows.iter().enumerate() {
            if matches!(row.kind, Kind::Comment | Kind::Blank) {
                rows.push(
                    div()
                        .flex()
                        .gap(px(10.))
                        .px(px(8.))
                        .py(px(3.))
                        .text_color(p.muted)
                        .child(div().w(px(36.)).text_right().child((i + 1).to_string()))
                        .child(if row.kind == Kind::Blank {
                            "(boş satır)".to_owned()
                        } else {
                            row.raw.clone()
                        })
                        .into_any_element(),
                );
                continue;
            }
            let mut inputs = div().flex().flex_wrap().gap(px(5.)).mt(px(4.));
            match row.kind {
                Kind::Memory => {
                    inputs = inputs.child(div().w(px(200.)).child(self.dropdown(
                        &format!("vmkey{i}"),
                        vec![
                            ("-Xmx".into(), "-Xmx (üst sınır)".into()),
                            ("-Xms".into(), "-Xms (başlangıç)".into()),
                            ("-Xss".into(), "-Xss (stack)".into()),
                        ],
                        &row.key,
                        p,
                        cx,
                        Rc::new(move |t, v, cx| t.vm_update(i, true, v, cx)),
                    )));
                }
                Kind::Raw => {}
                _ => {
                    let e = self.vm_input(i, true, &row.key.clone(), cx);
                    inputs = inputs.child(div().w(px(240.)).child(e));
                }
            }
            if row.kind == Kind::Toggle {
                inputs = inputs.child(div().w(px(160.)).child(self.dropdown(
                    &format!("vmval{i}"),
                    vec![
                        ("+".into(), "+ Açık".into()),
                        ("-".into(), "− Kapalı".into()),
                    ],
                    &row.value,
                    p,
                    cx,
                    Rc::new(move |t, v, cx| t.vm_update(i, false, v, cx)),
                )));
            } else {
                let e = self.vm_input(i, false, &row.value.clone(), cx);
                inputs = inputs.child(div().w(px(300.)).child(e));
            }
            rows.push(
                div()
                    .flex()
                    .gap(px(8.))
                    .items_center()
                    .px(px(8.))
                    .py(px(7.))
                    .my(px(4.))
                    .bg(p.panel)
                    .border_1()
                    .border_color(p.line)
                    .rounded(px(8.))
                    .child(
                        div()
                            .w(px(36.))
                            .text_right()
                            .text_color(p.muted)
                            .child((i + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(p.muted)
                                    .child(vm::label(row.kind)),
                            )
                            .child(inputs),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("vmrm:{i}")))
                            .text_color(p.bad)
                            .cursor_pointer()
                            .tab_index(0)
                            .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                            .child("Kaldır")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(m) = this.settings.vm.as_mut() {
                                    m.rows.remove(i);
                                }
                                this.settings.fields.clear();
                                this.mark_dirty(cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        let kinds = vec![
            ("memory".to_owned(), vm::label(Kind::Memory).to_owned()),
            ("property".to_owned(), vm::label(Kind::Property).to_owned()),
            ("xx".to_owned(), vm::label(Kind::Xx).to_owned()),
            ("toggle".to_owned(), vm::label(Kind::Toggle).to_owned()),
            ("raw".to_owned(), vm::label(Kind::Raw).to_owned()),
        ];
        let cur = match self.settings.new_vm_kind {
            Kind::Memory => "memory",
            Kind::Xx => "xx",
            Kind::Toggle => "toggle",
            Kind::Raw => "raw",
            _ => "property",
        };
        rows.push(
            div()
                .flex()
                .gap(px(6.))
                .my(px(6.))
                .child(div().w(px(240.)).child(self.dropdown(
                    "vmnew",
                    kinds,
                    cur,
                    p,
                    cx,
                    Rc::new(|t, v, cx| {
                        t.settings.new_vm_kind = match v.as_str() {
                            "memory" => Kind::Memory,
                            "xx" => Kind::Xx,
                            "toggle" => Kind::Toggle,
                            "raw" => Kind::Raw,
                            _ => Kind::Property,
                        };
                        cx.notify();
                    }),
                )))
                .child(
                    pill(p, "+ Seçenek ekle").on_click(cx.listener(|this, _, _, cx| {
                        let kind = this.settings.new_vm_kind;
                        if let Some(m) = this.settings.vm.as_mut() {
                            vm::add(m, kind);
                        }
                        this.settings.fields.clear();
                        this.mark_dirty(cx);
                    })),
                )
                .into_any_element(),
        );
        let scrolls = f32::from(self.form_scroll.max_offset().y) > 1.0;
        div()
            .relative()
            .h(px(420.))
            .mt(px(8.))
            .child(
                div()
                    .id("settings-vm")
                    .size_full()
                    .track_scroll(&self.form_scroll)
                    .overflow_y_scroll()
                    .pr(px(if scrolls { 21. } else { 6. }))
                    .children(rows),
            )
            .children(self.scrollbar(crate::ui::Sb::Form, p, cx))
            .into_any_element()
    }

    fn vm_update(&mut self, i: usize, key: bool, v: String, cx: &mut Context<Self>) {
        if let Some(row) = self.settings.vm.as_mut().and_then(|m| m.rows.get_mut(i)) {
            let slot = if key { &mut row.key } else { &mut row.value };
            if *slot != v {
                *slot = v;
                row.changed = true;
                self.mark_dirty(cx);
            }
        }
    }

    fn vm_input(
        &mut self,
        i: usize,
        key: bool,
        initial: &str,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let id = format!("vm\u{1f}{i}\u{1f}{}", if key { "key" } else { "value" });
        if let Some(e) = self.settings.fields.get(&id) {
            return e.clone();
        }
        let input = cx.new(|cx| TextInput::new(cx, "", &id));
        input.update(cx, |t, _| t.set_initial(initial));
        let sub = cx.subscribe(&input, move |this, input, e: &TextInputEvent, cx| {
            if matches!(e, TextInputEvent::Changed) {
                let v = input.read(cx).text().to_owned();
                this.vm_update(i, key, v, cx);
            }
        });
        self.settings.subs.push(sub);
        self.settings.fields.insert(id, input.clone());
        input
    }

    /// Açılır liste (HTML <select> karşılığı).
    pub(crate) fn dropdown(
        &mut self,
        id: &str,
        options: Vec<(String, String)>,
        current: &str,
        p: &Palette,
        cx: &mut Context<Self>,
        on_pick: PickFn,
    ) -> AnyElement {
        let open = self.settings.select_open.as_deref() == Some(id);
        let label = options
            .iter()
            .find(|(v, _)| v == current)
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| current.to_owned());
        let id_owned = id.to_owned();
        let mut root = div().relative().child(
            div()
                .id(SharedString::from(format!("dd:{id}")))
                .px(px(11.))
                .py(px(5.))
                .border_1()
                .border_color(if open { p.accent } else { p.line })
                .rounded(px(8.))
                .bg(p.panel)
                .pl(px(16.))
                .pr(px(10.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                .child(div().truncate().child(label))
                .child(div().flex_none().text_size(px(12.)).child("˅"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.select_open =
                        if this.settings.select_open.as_deref() == Some(id_owned.as_str()) {
                            None
                        } else {
                            Some(id_owned.clone())
                        };
                    cx.notify();
                })),
        );
        if open {
            root = root.child(
                gpui::deferred(
                    div()
                        .id(SharedString::from(format!("ddl:{id}")))
                        .absolute()
                        .top(px(34.))
                        .left_0()
                        .w_full()
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .occlude()
                        .bg(p.panel)
                        .border_1()
                        .border_color(p.line)
                        .rounded(px(8.))
                        .py(px(4.))
                        .children(options.into_iter().map(|(v, l)| {
                            let cur = v == current;
                            let pick = on_pick.clone();
                            let value = v.clone();
                            div()
                                .id(SharedString::from(format!("ddo:{id}:{v}")))
                                .px(px(11.))
                                .py(px(3.))
                                .cursor_pointer()
                                .tab_index(0)
                                .focus_visible(|s| {
                                    s.border_1().border_color(crate::theme::FOCUS_RING)
                                })
                                .when(cur, |d| d.bg(p.accent_soft).text_color(p.accent))
                                .hover(|d| d.bg(p.accent_soft))
                                .child(l)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.select_open = None;
                                    pick(this, value.clone(), cx);
                                }))
                        })),
                )
                .with_priority(1),
            );
        }
        root.into_any_element()
    }

    pub(crate) fn settings_body(&mut self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.settings.busy;
        let has = self.settings.doc.is_some();
        let vmopt = !self.settings.target.is_empty();
        let mut targets = vec![(String::new(), "pist.toml (servisler ve env)".to_owned())];
        targets.extend(
            self.data
                .services
                .iter()
                .filter(|s| s.jar)
                .map(|s| (s.name.clone(), format!("{}.vmoptions", s.name))),
        );
        let target = self.settings.target.clone();
        let target_dd = self.dropdown(
            "target",
            targets,
            &target,
            p,
            cx,
            Rc::new(|t, v, cx| {
                if t.settings.busy || v == t.settings.target {
                    return;
                }
                if t.settings.dirty && !t.settings.closing_armed {
                    t.settings.closing_armed = true;
                    t.settings.result = "Kaydedilmemiş ayar değişiklikleri var. Kaydetmeden devam etmek için tekrar seç.".into();
                    cx.notify();
                    return;
                }
                t.settings.target = v;
                t.load_file(cx);
            }),
        );
        let form_on = self.settings.form_view;
        let views = div()
            .flex()
            .child(
                pill(p, "Form")
                    .rounded_r_none()
                    .when(form_on, |d| {
                        d.bg(p.accent_soft)
                            .border_color(p.accent)
                            .text_color(p.accent)
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.switch_view(true, cx))),
            )
            .child(
                pill(p, "Dosya")
                    .rounded_l_none()
                    .ml(px(-1.))
                    .when(!form_on, |d| {
                        d.bg(p.accent_soft)
                            .border_color(p.accent)
                            .text_color(p.accent)
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.switch_view(false, cx))),
            );
        let info = self
            .settings
            .doc
            .as_ref()
            .map(|d| {
                format!(
                    "{}{}",
                    d.path,
                    if d.exists {
                        " · Yerel dosya"
                    } else {
                        " · Dosya yok; Kaydet oluşturur"
                    }
                )
            })
            .unwrap_or_default();
        let main: AnyElement = if has && form_on {
            if vmopt {
                self.vm_view(p, cx)
            } else if self.settings.form.is_some() {
                self.form_view(p, cx)
            } else {
                div().h(px(420.)).into_any_element()
            }
        } else {
            div()
                .mt(px(8.))
                .h(px(320.))
                .child(self.settings.area.clone())
                .into_any_element()
        };
        let result = self.settings.result.clone();
        div()
            .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child("Ayarlar"))
            .child(div().flex().items_center().gap(px(8.)).py(px(4.)).child(div().w(px(280.)).child(target_dd)).child(div().flex_1()).when(has, |d| d.child(views)))
            .child(div().text_size(px(11.)).text_color(p.muted).mt(px(4.)).child(info))
            .child(main)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(10.))
                    .child(div().text_size(px(12.)).child(result))
                    .child(pill(p, "Yeniden yükle").when(busy, |d| d.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| {
                        if this.settings.busy {
                            return;
                        }
                        if this.settings.dirty && !this.settings.closing_armed {
                            this.settings.closing_armed = true;
                            this.settings.result = "Kaydedilmemiş ayar değişiklikleri var. Kaydetmeden devam etmek için tekrar bas.".into();
                            cx.notify();
                            return;
                        }
                        this.load_file(cx);
                    })))
                    .when(!vmopt, |d| d.child(pill(p, "Repoları tara").when(busy || !has, |d| d.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| this.scan_repos(cx)))))
                    .child(
                        pill(p, "Kaydet")
                            .bg(p.accent)
                            .border_color(p.accent)
                            .text_color(p.on_accent)
                            .when(busy || !has, |d| d.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| this.save_settings(cx))),
                    ),
            )
            .into_any_element()
    }
}

#[allow(unused)]
fn _w(_: &Window) {}
