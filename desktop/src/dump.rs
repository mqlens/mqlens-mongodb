//! Writing a server, a database or a collection to files with `mongodump`.

use crate::document::Place;
use crate::export::ask_to_replace;
use crate::language::{t, tf};
use crate::tasks::{State, Tasks, documents};
use crate::tools::Tool;
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    radio::{Radio, RadioGroup},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FontWeight, IntoElement, Role, SharedString,
    Subscription, Window, div, px,
};
use mqlens_core::dump::{Dump, today};
use std::path::PathBuf;

pub struct Closed;

pub struct DumpView {
    /// Without a database it is the whole server, without a collection the
    /// whole database.
    place: Place,
    name: SharedString,
    tool: Entity<Tool>,
    archive: bool,
    gzip: bool,
    users: bool,
    scan: bool,
    path: Entity<InputState>,
    /// The file that may be replaced.
    agreed: Option<PathBuf>,
    query: Entity<InputState>,
    error: Option<SharedString>,
    tasks: Entity<Tasks>,
    /// The number of the task that was started last.
    task: Option<usize>,
    _changes: Vec<Subscription>,
}

impl EventEmitter<Closed> for DumpView {}

impl DumpView {
    /// `server` is what the connection is called.
    pub fn new(
        place: Place,
        server: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name: SharedString = match (place.database.is_empty(), place.collection.is_empty()) {
            (true, _) => server.clone(),
            (_, true) => place.database.clone().into(),
            _ => place.to_string().into(),
        };
        // It may have signs that no file name can have.
        let file = name.replace(|c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c), "_");
        let path = std::env::home_dir()
            .unwrap_or_default()
            .join(format!("{file}-{}.archive.gz", today()));
        let path = cx.new(|cx| {
            InputState::new(window, cx).default_value(path.to_string_lossy().into_owned())
        });
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("All documents")));
        let tool = cx.new(|cx| Tool::of("mongodump", &place.connection, cx));
        let tasks = Tasks::all(cx);
        let mut changes = vec![
            cx.observe(&tool, |_, _, cx| cx.notify()),
            cx.observe(&tasks, |_, _, cx| cx.notify()),
        ];
        for input in [&path, &query] {
            changes.push(cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.error = None;
                    cx.notify();
                }
            }));
        }
        Self {
            place,
            name,
            tool,
            archive: true,
            gzip: true,
            users: false,
            scan: false,
            path,
            agreed: None,
            query,
            error: None,
            tasks,
            task: None,
            _changes: changes,
        }
    }

    /// What the name ends with; a folder ends with nothing.
    fn ending(&self) -> &'static str {
        match (self.archive, self.gzip) {
            (false, _) => "",
            (true, false) => ".archive",
            (true, true) => ".archive.gz",
        }
    }

    /// Changes how it is saved, and the name with it.
    fn change(
        &mut self,
        change: impl FnOnce(&mut Self),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.ending();
        change(self);
        let path = self.path.read(cx).value();
        if let Some(name) = path.strip_suffix(before) {
            let path = format!("{name}{}", self.ending());
            self.path
                .update(cx, |input, cx| input.set_value(path, window, cx));
        }
        self.error = None;
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = PathBuf::from(self.path.read(cx).value().to_string());
        let home = std::env::home_dir().unwrap_or_default();
        let folder = typed.parent().filter(|folder| folder.is_dir());
        let name = typed.file_name().map(|name| name.to_string_lossy());
        let chosen = cx.prompt_for_new_path(folder.unwrap_or(&home), name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            this.update_in(cx, |this, window, cx| {
                match chosen {
                    Ok(Ok(Some(path))) => {
                        let text = path.to_string_lossy().into_owned();
                        this.path
                            .update(cx, |input, cx| input.set_value(text, window, cx));
                        this.error = None;
                        // The system has asked about replacing it.
                        this.agreed = Some(path);
                    }
                    Ok(Err(error)) => this.error = Some(error.to_string().into()),
                    // Nothing was chosen.
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn is_ready(&self, cx: &App) -> bool {
        let tasks = self.tasks.read(cx);
        let state = self.task.and_then(|task| tasks.state(task));
        self.tool.read(cx).path().is_some() && !matches!(state, Some((State::Running(_), _)))
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = PathBuf::from(self.path.read(cx).value().to_string());
        if !path.is_absolute() || (self.archive && path.is_dir()) {
            self.error = Some(t("Type the whole path of what to write, or choose it.").into());
            cx.notify();
            return;
        }
        let agreed = self.agreed.take();
        if self.archive && agreed.as_ref() != Some(&path) && path.exists() {
            let this = cx.entity();
            ask_to_replace(path.clone(), window, cx, move |cx| {
                this.update(cx, |this, cx| this.write(path.clone(), cx));
            });
            return;
        }
        self.write(path, cx);
    }

    fn write(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(tool) = self.tool.read(cx).path().filter(|_| self.is_ready(cx)) else {
            return;
        };
        let what = Dump {
            database: self.place.database.clone(),
            collection: self.place.collection.clone(),
            query: self.query.read(cx).value().to_string(),
            to: path.clone(),
            archive: self.archive,
            gzip: self.gzip,
            users: self.users,
            scan: self.scan,
        };
        let connection = self.place.connection.clone();
        let name = tf("Dump {name}", &[("name", &self.name)]);
        let task = self.tasks.update(cx, |tasks, cx| {
            tasks.start(name, None, Some(path), cx, |tell| async move {
                let tell = |done| {
                    tell.send(done).ok();
                };
                let done = connection.dump(&tool, &what, &tell).await?;
                Ok(match done {
                    Some(done) => tf("{documents} dumped", &[("documents", &documents(done))]),
                    None => t("Dumped by the MQLens Server").into(),
                })
            })
        });
        (self.task, self.error) = (Some(task), None);
        cx.notify();
    }

    fn render_form(&self, cx: &Context<Self>) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let check = |id: &'static str, name: &'static str, on: bool, set: fn(&mut Self, bool)| {
            Checkbox::new(id)
                .label(name)
                .checked(on)
                .on_click(cx.listener(move |this, on: &bool, window, cx| {
                    this.change(|this| set(this, *on), window, cx)
                }))
        };
        let part = |name: &'static str| {
            v_flex()
                .flex_none()
                .gap(px(8.))
                .child(div().font_weight(FontWeight::MEDIUM).child(name))
        };
        let (database, collection) = (&self.place.database, &self.place.collection);
        let accounts =
            !database.is_empty() && collection.is_empty() && self.place.connection.may_look_into();
        v_flex()
            .id("dump-form")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(24.))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(680.))
                    .gap(px(22.))
                    .child(
                        part(t("Save as"))
                            .child(
                                RadioGroup::vertical("dump-as-group")
                                    .selected_index(Some(usize::from(!self.archive)))
                                    .children([
                                        Radio::new(("dump-as", 0usize))
                                            .label(t("One archive file, easier to move and store")),
                                        Radio::new(("dump-as", 1usize))
                                            .label(t("A folder with a file for each collection")),
                                    ])
                                    .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                        let archive = *ix == 0;
                                        this.change(|this| this.archive = archive, window, cx)
                                    })),
                            )
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Input::new(&self.path)
                                                .id("dump-path")
                                                .aria_label(t("Where to"))
                                                .font_family(mono.clone()),
                                        ),
                                    )
                                    .child(
                                        Button::new("dump-browse")
                                            .outline()
                                            .label(t("Browse"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.browse(window, cx)
                                            })),
                                    ),
                            ),
                    )
                    .when(!collection.is_empty(), |form| {
                        form.child(
                            part(t("Only documents matching")).child(
                                Input::new(&self.query)
                                    .id("dump-query")
                                    .aria_label(t("Only documents matching"))
                                    .font_family(mono),
                            ),
                        )
                    })
                    .child(
                        part(t("Options"))
                            .child(check(
                                "dump-gzip",
                                t("Compress with gzip"),
                                self.gzip,
                                |this, on| this.gzip = on,
                            ))
                            .when(accounts, |part| {
                                part.child(check(
                                    "dump-users",
                                    t("Include the database's users and roles"),
                                    self.users,
                                    |this, on| this.users = on,
                                ))
                            })
                            .child(check(
                                "dump-scan",
                                t("Read without indexes, slower but works when one is damaged"),
                                self.scan,
                                |this, on| this.scan = on,
                            )),
                    ),
            )
    }

    fn render_status(&self, cx: &Context<Self>) -> AnyElement {
        let tasks = self.tasks.read(cx);
        let state = self.task.and_then(|task| tasks.state(task));
        let error = match &state {
            _ if self.error.is_some() => self.error.as_ref(),
            Some((State::Failed(error), _)) => Some(error),
            _ => None,
        };
        if let Some(error) = error {
            return alert("dump-error", error).into_any_element();
        }
        let text: SharedString = match state {
            Some((_, status)) => status,
            None if self.place.database.is_empty() => format!(
                "{} {}",
                t("Users and roles of the server are included."),
                t("It goes on in the background.")
            )
            .into(),
            None => t("It goes on in the background.").into(),
        };
        div()
            .id("dump-status")
            .role(Role::Status)
            .aria_label(text.clone())
            .test_support()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    }
}

/// The top of a page about dumps, with the tool it uses.
pub fn head(
    close: Button,
    name: String,
    tool: &Entity<Tool>,
    cx: &App,
) -> impl IntoElement + use<> {
    bar(cx)
        .child(
            close
                .ghost()
                .small()
                .icon(IconName::ArrowLeft)
                .accessibility_label(t("Back"))
                .tooltip(t("Back")),
        )
        .child(title(name))
        .children(tool.read(cx).version().map(|version| {
            div()
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .child(version)
        }))
}

impl Render for DumpView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.tool.read(cx).path().is_some();
        let close = Button::new("close-dump").on_click(cx.listener(|_, _, _, cx| cx.emit(Closed)));
        panel(cx)
            .size_full()
            .child(head(
                close,
                tf("Dump {name}", &[("name", &self.name)]),
                &self.tool,
                cx,
            ))
            .when(!ready, |page| page.child(self.tool.clone()))
            .when(ready, |page| {
                page.child(self.render_form(cx)).child(
                    h_flex()
                        .min_h(px(52.))
                        .flex_none()
                        .px(px(16.))
                        .py(px(8.))
                        .gap(px(16.))
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(div().flex_1().min_w_0().child(self.render_status(cx)))
                        .child(
                            Button::new("start-dump")
                                .primary()
                                .label(t("Start dump"))
                                .disabled(!self.is_ready(cx))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.start(window, cx)),
                                ),
                        ),
                )
            })
    }
}
