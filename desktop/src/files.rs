//! The files of one GridFS bucket, to store, fetch, rename and delete.

use crate::document::{Place, unless_unsaved};
use crate::documents::Documents;
use crate::engine;
use crate::highlight;
use crate::indexes::bytes;
use crate::language::{t, tf};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    table::{DataTable, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, PathPromptOptions, Role, SharedString,
    Subscription, Task, Window, div, px, relative,
};
use mqlens_core::connect::Page;
use mqlens_core::files::StoredFile;
use mqlens_core::query_text::parse;
use std::path::PathBuf;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

pub struct FilesView {
    /// The bucket stands in for a collection.
    place: Place,
    filter: Entity<InputState>,
    files: Vec<StoredFile>,
    more: bool,
    /// Once they are listed.
    table: Option<(Entity<TableState<Documents>>, Subscription)>,
    beside: Option<Beside>,
    /// The last work that was done.
    done: String,
    error: Option<SharedString>,
    work: Option<Work>,
    _reading: Task<()>,
    _filtering: Subscription,
}

enum Beside {
    File {
        file: Box<StoredFile>,
        name: Entity<InputState>,
        text: Entity<EditorState>,
        _typing: Subscription,
    },
    Upload {
        files: Vec<Upload>,
        metadata: Entity<EditorState>,
    },
}

struct Upload {
    path: PathBuf,
    /// What it is called on this computer.
    label: SharedString,
    size: u64,
    name: Entity<InputState>,
}

/// What goes on. Dropping this stops it.
struct Work {
    doing: String,
    sent: u64,
    total: u64,
    _work: Task<()>,
    _progress: Task<()>,
}

/// What was done, and what of it failed.
type Done = (String, Option<String>);

impl FilesView {
    pub fn new(place: Place, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t("Part of a name")));
        let filtering = cx.subscribe_in(&filter, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.read(window, cx);
            }
        });
        let mut this = Self {
            place,
            filter,
            files: Vec::new(),
            more: false,
            table: None,
            beside: None,
            done: String::new(),
            error: None,
            work: None,
            _reading: Task::ready(()),
            _filtering: filtering,
        };
        this.read(window, cx);
        this
    }

    /// Whether leaving loses something.
    pub fn is_changed(&self, cx: &App) -> bool {
        self.work.is_some() || self.is_edited(cx)
    }

    fn is_edited(&self, cx: &App) -> bool {
        match &self.beside {
            Some(Beside::File { file, name, .. }) => name.read(cx).value() != file.name,
            Some(Beside::Upload { .. }) => true,
            None => false,
        }
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (place, part) = (
            self.place.clone(),
            self.filter.read(cx).value().trim().to_string(),
        );
        let read = engine::run(async move {
            let files = place
                .connection
                .files(&place.database, &place.collection, &part);
            files.await
        });
        self._reading = cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| {
                match read {
                    Ok((files, more)) => {
                        this.more = more;
                        this.show(files, window, cx);
                    }
                    Err(error) => {
                        this.table = None;
                        this.error = Some(error.into());
                    }
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn show(&mut self, files: Vec<StoredFile>, window: &mut Window, cx: &mut Context<Self>) {
        let row = |file: &StoredFile| {
            vec![
                file.name.clone(),
                bytes(file.size),
                file.uploaded.clone(),
                file.kind.clone(),
            ]
        };
        let page = Page {
            columns: [t("Name"), t("Size"), t("Uploaded"), t("Type")]
                .map(String::from)
                .into(),
            rows: files.iter().map(row).collect(),
            documents: Vec::new(),
            more: false,
        };
        let widths = [260., 90., 170., 180.];
        let table = cx.new(|cx| {
            TableState::new(Documents::new(page).widths(&widths), window, cx).sortable(false)
        });
        let select = cx.subscribe_in(&table, window, |this, _, event, window, cx| {
            if let TableEvent::SelectRow(row) = event
                && let Some(file) = this.files.get(*row).cloned()
            {
                this.change(window, cx, move |this, window, cx| {
                    this.open(file.clone(), window, cx)
                });
            }
        });
        self.table = Some((table, select));
        self.files = files;
    }

    /// Goes on with `then`, which leaves what is beside the list.
    fn change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let unsaved = self.is_edited(cx);
        unless_unsaved(self, unsaved, window, cx, move |this, window, cx| {
            this.error = None;
            then(this, window, cx);
            cx.notify();
        });
    }

    fn editor(text: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<EditorState> {
        let text = text.to_string();
        cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .soft_wrap(false)
                .default_value(text);
            editor.set_highlighter_factory(highlight::factory(), cx);
            editor
        })
    }

    fn open(&mut self, file: StoredFile, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(file.name.clone()));
        // The button waits for another name.
        let typing = cx.subscribe(&name, |_, _, _: &InputEvent, cx| cx.notify());
        self.beside = Some(Beside::File {
            text: Self::editor(&file.text, window, cx),
            file: file.into(),
            name,
            _typing: typing,
        });
    }

    /// Asks which files to upload.
    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            this.update_in(cx, |this, window, cx| {
                match chosen {
                    Ok(Ok(Some(paths))) => this.prepare(paths, window, cx),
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

    fn prepare(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let files = paths.into_iter().map(|path| {
            let label = path.file_name().unwrap_or_default().to_string_lossy();
            let label: SharedString = label.into_owned().into();
            Upload {
                // One that cannot be read says so when its turn comes.
                size: path.metadata().map_or(0, |about| about.len()),
                name: cx.new(|cx| InputState::new(window, cx).default_value(label.clone())),
                label,
                path,
            }
        });
        let files = files.collect();
        let metadata = Self::editor("{  }", window, cx);
        self.beside = Some(Beside::Upload { files, metadata });
    }

    /// Starts `work`, which tells how far it is, and lists the files again
    /// when it is done.
    fn start<F: Future<Output = Result<Done, String>> + Send + 'static>(
        &mut self,
        doing: String,
        total: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(UnboundedSender<u64>) -> F,
    ) {
        let (tell, mut told) = unbounded_channel();
        let work = engine::run(work(tell));
        let progress = cx.spawn(async move |this, cx| {
            while let Some(sent) = told.recv().await {
                this.update(cx, |this, cx| {
                    if let Some(work) = &mut this.work {
                        work.sent = sent;
                        cx.notify();
                    }
                })
                .ok();
            }
        });
        let work = cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| {
                this.work = None;
                match done {
                    Ok((done, failed)) => {
                        this.done = done;
                        this.error = failed.map(Into::into);
                        this.read(window, cx);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
        self.error = None;
        self.done.clear();
        self.work = Some(Work {
            doing,
            sent: 0,
            total,
            _work: work,
            _progress: progress,
        });
        cx.notify();
    }

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.work = None;
        self.done = format!("{} ", t("Stopped."));
        self.read(window, cx);
        cx.notify();
    }

    fn upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Beside::Upload { files, metadata }) = &self.beside else {
            return;
        };
        let metadata = metadata.read(cx).value().to_string();
        if let Err(error) = parse(&metadata) {
            self.error = Some(error.into());
            return cx.notify();
        }
        let total = files.iter().map(|file| file.size).sum();
        let doing = match &files[..] {
            [file] => tf("Uploading {name}", &[("name", &file.label)]),
            files => tf(
                "Uploading {count} files",
                &[("count", &files.len().to_string())],
            ),
        };
        let files: Vec<_> = files
            .iter()
            .map(|file| {
                let name = file.name.read(cx).value().to_string();
                (file.path.clone(), file.label.clone(), file.size, name)
            })
            .collect();
        let place = self.place.clone();
        self.beside = None;
        self.start(doing, total, window, cx, |tell| async move {
            let (mut before, mut failed) = (0, Vec::new());
            for (path, label, size, name) in &files {
                let tell = |sent| {
                    tell.send(before + sent).ok();
                };
                let (database, bucket) = (&place.database, &place.collection);
                let upload = place
                    .connection
                    .upload(database, bucket, path, name, &metadata, &tell);
                if let Err(error) = upload.await {
                    failed.push(format!("{label}: {error}"));
                }
                before += size;
            }
            let done = files.len() - failed.len();
            let done = match files.len() {
                1 if done == 1 => tf("Uploaded {name}.", &[("name", &files[0].3)]) + " ",
                1 => String::new(),
                all => {
                    let values = [("done", &*done.to_string()), ("total", &all.to_string())];
                    tf("Uploaded {done} of {total} files.", &values) + " "
                }
            };
            Ok((done, (!failed.is_empty()).then(|| failed.join("\n"))))
        });
    }

    fn opened(&self) -> Option<StoredFile> {
        match &self.beside {
            Some(Beside::File { file, .. }) => Some(StoredFile::clone(file)),
            _ => None,
        }
    }

    fn download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.opened() else { return };
        // A name in the bucket may look like a path.
        let name = file.name.rsplit(['/', '\\']).next().map(str::to_string);
        let folder = std::env::home_dir().unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&folder, name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            this.update_in(cx, |this, window, cx| match chosen {
                Ok(Ok(Some(path))) if this.work.is_none() => this.fetch(file, path, window, cx),
                Ok(Err(error)) => {
                    this.error = Some(error.to_string().into());
                    cx.notify();
                }
                // Nothing was chosen.
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn fetch(
        &mut self,
        file: StoredFile,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = self.place.clone();
        let doing = tf("Downloading {name}", &[("name", &file.name)]);
        self.start(doing, file.size, window, cx, |tell| async move {
            let tell = |fetched| {
                tell.send(fetched).ok();
            };
            let (database, bucket) = (&place.database, &place.collection);
            let fetch = place
                .connection
                .download(database, bucket, &file, &path, &tell);
            fetch.await?;
            Ok((
                tf("Downloaded {name}.", &[("name", &file.name)]) + " ",
                None,
            ))
        });
    }

    fn can_rename(&self, cx: &App) -> bool {
        self.work.is_none() && self.opened().is_some() && self.is_edited(cx)
    }

    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Beside::File { file, name, .. }) = &self.beside else {
            return;
        };
        let (place, file) = (self.place.clone(), file.clone());
        let name = name.read(cx).value().to_string();
        if name.trim().is_empty() {
            self.error = Some(t("Type a name.").into());
            return cx.notify();
        }
        self.beside = None;
        let doing = tf("Renaming {name}", &[("name", &file.name)]);
        self.start(doing, 0, window, cx, |_| async move {
            let (database, bucket) = (&place.database, &place.collection);
            let rename = place.connection.rename_file(database, bucket, &file, &name);
            rename.await?;
            Ok((
                tf(
                    "Renamed {name} to {new}.",
                    &[("name", &file.name), ("new", &name)],
                ) + " ",
                None,
            ))
        });
    }

    fn ask_to_delete(&self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        let Some(file) = self.opened() else { return };
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (this, file) = (this.clone(), file.clone());
            dialog
                .confirm()
                .title(t("Delete this file?"))
                .description(tf(
                    "{name}, {size}. This cannot be undone.",
                    &[("name", &file.name), ("size", &bytes(file.size))],
                ))
                .ok_text(t("Delete file"))
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let file = file.clone();
                    this.update(cx, |this, cx| this.delete(file, window, cx));
                    true
                })
        });
    }

    fn delete(&mut self, file: StoredFile, window: &mut Window, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        let place = self.place.clone();
        self.beside = None;
        let doing = tf("Deleting {name}", &[("name", &file.name)]);
        self.start(doing, 0, window, cx, |_| async move {
            let (database, bucket) = (&place.database, &place.collection);
            place
                .connection
                .delete_file(database, bucket, &file)
                .await?;
            Ok((tf("Deleted {name}.", &[("name", &file.name)]) + " ", None))
        });
    }

    fn summary(&self) -> SharedString {
        if let Some(work) = &self.work {
            return match work.sent.min(work.total) * 100 {
                _ if work.total == 0 => work.doing.clone(),
                sent => format!("{}, {}%", work.doing, sent / work.total),
            }
            .into();
        }
        if self.table.is_none() {
            let reading = self.error.is_none();
            return if reading { t("Reading files") } else { "" }.into();
        }
        let size = bytes(self.files.iter().map(|file| file.size).sum());
        let files = match self.files.len() {
            count if self.more => tf(
                "The first {count} files. Filter to find others",
                &[("count", &count.to_string())],
            ),
            0 => t("No files").into(),
            1 => tf("1 file, {size}", &[("size", &size)]),
            count => tf(
                "{count} files, {size}",
                &[("count", &count.to_string()), ("size", &size)],
            ),
        };
        format!("{}{files}", self.done).into()
    }

    fn render_beside(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let mono = cx.theme().mono_font_family.clone();
        let busy = self.work.is_some();
        let writable = self.place.writable;
        let head = |name: String| {
            bar(cx).justify_between().child(title(name)).child(
                Button::new("close-file")
                    .ghost()
                    .small()
                    .icon(IconName::X)
                    .accessibility_label(t("Close"))
                    .tooltip(t("Close"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.change(window, cx, |this, _, _| this.beside = None)
                    })),
            )
        };
        let foot = h_flex()
            .h(px(52.))
            .flex_none()
            .px(px(16.))
            .gap(px(8.))
            .justify_end()
            .border_t_1()
            .border_color(cx.theme().border);
        let text = |id: &'static str, name: &'static str, editor: Editor| {
            div().id(id).test_support().flex_1().min_h(px(120.)).child(
                editor
                    .bordered(false)
                    .aria_label(name)
                    .font_family(mono.clone())
                    .h(relative(1.)),
            )
        };
        let shown = match self.beside.as_ref()? {
            Beside::File {
                file,
                name,
                text: about,
                ..
            } => panel(cx)
                .size_full()
                .child(head(file.name.clone()))
                .child(
                    v_flex()
                        .flex_none()
                        .p(px(16.))
                        .gap(px(6.))
                        .child(t("Name"))
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .child(
                                    Input::new(name)
                                        .id("file-name")
                                        .aria_label(t("Name"))
                                        .disabled(!writable || busy)
                                        .flex_1(),
                                )
                                .when(writable, |this| {
                                    this.child(
                                        Button::new("rename-file")
                                            .outline()
                                            .label(t("Rename"))
                                            .disabled(!self.can_rename(cx))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.rename(window, cx)
                                            })),
                                    )
                                }),
                        ),
                )
                .child(text(
                    "file-text",
                    t("About the file"),
                    Editor::new(about).readonly(true),
                ))
                .child(
                    foot.when(writable, |this| {
                        this.child(
                            Button::new("delete-file")
                                .ghost()
                                .icon(IconName::Trash)
                                .label(t("Delete"))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.ask_to_delete(window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("download")
                            .primary()
                            .label(t("Download"))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.download(window, cx))),
                    ),
                ),
            Beside::Upload { files, metadata } => {
                let several = files.len() > 1;
                let names = files.iter().enumerate().map(|(ix, file)| {
                    let muted = cx.theme().muted_foreground;
                    v_flex()
                        .flex_none()
                        .gap(px(6.))
                        .child(
                            h_flex()
                                .justify_between()
                                .gap(px(8.))
                                .child(div().min_w_0().truncate().child(file.label.clone()))
                                .child(div().text_color(muted).child(bytes(file.size))),
                        )
                        .child(
                            Input::new(&file.name)
                                .id(("upload-name", ix))
                                .aria_label(tf("Name of {name}", &[("name", &file.label)])),
                        )
                });
                let (what, start) = match files.len() {
                    1 => (t("Upload 1 file").to_string(), t("Upload").to_string()),
                    count => {
                        let what = tf("Upload {count} files", &[("count", &count.to_string())]);
                        (what.clone(), what)
                    }
                };
                panel(cx)
                    .size_full()
                    .child(head(what))
                    .child(
                        v_flex()
                            .id("upload-names")
                            .max_h(relative(0.5))
                            .overflow_y_scroll()
                            .p(px(16.))
                            .gap(px(12.))
                            .children(names),
                    )
                    .child(div().flex_none().px(px(16.)).pb(px(8.)).child(if several {
                        t("Metadata for all of them")
                    } else {
                        t("Metadata")
                    }))
                    .child(text(
                        "upload-metadata",
                        t("Metadata"),
                        Editor::new(metadata),
                    ))
                    .child(
                        foot.child(
                            Button::new("start-upload")
                                .primary()
                                .label(start)
                                .disabled(busy)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.upload(window, cx)),
                                ),
                        ),
                    )
            }
        };
        Some(shown.into_any_element())
    }
}

impl Render for FilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = self.summary();
        let busy = self.work.is_some();
        let list = panel(cx)
            .flex_1()
            .min_w_0()
            .child(
                bar(cx)
                    .justify_between()
                    .child(title(tf(
                        "Files in {place}",
                        &[("place", &self.place.to_string())],
                    )))
                    .when(self.place.writable, |this| {
                        this.child(
                            Button::new("upload")
                                .outline()
                                .small()
                                .icon(IconName::Upload)
                                .label(t("Upload"))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.change(window, cx, Self::choose)
                                })),
                        )
                    }),
            )
            .child(
                div().flex_none().px(px(16.)).py(px(10.)).child(
                    Input::new(&self.filter)
                        .id("files-filter")
                        .aria_label(t("Filter by name")),
                ),
            )
            .children(self.error.as_ref().map(|error| {
                let error = alert("files-error", error);
                div().flex_none().px(px(16.)).pb(px(10.)).child(error)
            }))
            .child(
                div().flex_1().min_h_0().children(
                    self.table
                        .as_ref()
                        .map(|(table, _)| DataTable::new(table).bordered(false)),
                ),
            )
            .child(
                h_flex()
                    .h(px(42.))
                    .flex_none()
                    .px(px(16.))
                    .justify_between()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .id("files-summary")
                            .role(Role::Status)
                            .aria_label(summary.clone())
                            .test_support()
                            .min_w_0()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    )
                    // Only a transfer can be stopped halfway.
                    .when(
                        self.work.as_ref().is_some_and(|work| work.total > 0),
                        |this| {
                            this.child(
                                Button::new("stop")
                                    .outline()
                                    .small()
                                    .label(t("Stop"))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.stop(window, cx)),
                                    ),
                            )
                        },
                    ),
            );
        h_flex().size_full().gap(px(8.)).child(list).children(
            self.render_beside(cx)
                .map(|beside| div().w(px(420.)).flex_none().h_full().child(beside)),
        )
    }
}
