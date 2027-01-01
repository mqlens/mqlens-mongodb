//! The indexes of one collection, with what they cost and how much they help.

use crate::document::{Place, unless_unsaved};
use crate::documents::Documents;
use crate::engine;
use crate::highlight;
use crate::language::{known, t, tf};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    table::{DataTable, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, IntoElement, Role, SharedString, Subscription,
    Task, Window, div, px, relative,
};
use mqlens_core::connect::Page;
use mqlens_core::indexes::{Index, Use};
use std::collections::HashMap;

const NEW_INDEX: &str = "{\n  key: {  }\n}";

pub struct IndexesView {
    place: Place,
    indexes: Vec<Index>,
    used: HashMap<String, Use>,
    /// Once they are listed.
    table: Option<(Entity<TableState<Documents>>, Subscription)>,
    beside: Option<Beside>,
    error: Option<SharedString>,
    /// Why the sizes and uses are missing.
    unmeasured: Option<SharedString>,
    writing: Option<Task<()>>,
    _reading: Task<()>,
}

enum Beside {
    /// The index of this name, and the box its name is typed in to drop it.
    Chosen {
        name: SharedString,
        typed: Entity<InputState>,
        _enter: Subscription,
    },
    New {
        editor: Entity<EditorState>,
        _enter: Subscription,
    },
}

/// To go back to the documents.
pub struct Closed;

impl EventEmitter<Closed> for IndexesView {}

/// In the language of the app.
fn properties(index: &Index) -> Vec<String> {
    index.properties.iter().map(|said| known(said)).collect()
}

pub fn bytes(size: u64) -> String {
    let (mut size, mut unit) = (size as f64, "bytes");
    for larger in ["KB", "MB", "GB", "TB"] {
        if size < 1024. {
            break;
        }
        (size, unit) = (size / 1024., larger);
    }
    let digits = usize::from(size < 10. && unit != "bytes" && size.fract() >= 0.05);
    format!("{size:.digits$} {unit}")
}

impl IndexesView {
    pub fn new(place: Place, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            place,
            indexes: Vec::new(),
            used: HashMap::new(),
            table: None,
            beside: None,
            error: None,
            unmeasured: None,
            writing: None,
            _reading: Task::ready(()),
        };
        this.read(window, cx);
        this
    }

    pub fn is_changed(&self, cx: &App) -> bool {
        self.writing.is_some()
            || matches!(&self.beside, Some(Beside::New { editor, .. }) if editor.read(cx).value() != NEW_INDEX)
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place.clone();
        let read = engine::run(async move {
            let (database, collection) = (&place.database, &place.collection);
            let indexes = place.connection.indexes(database, collection).await?;
            // They show without their sizes too.
            let used = place.connection.index_use(database, collection).await;
            Ok((indexes, used))
        });
        self._reading = cx.spawn_in(window, async move |this, cx| {
            let read: Result<_, String> = read.await;
            this.update_in(cx, |this, window, cx| {
                match read {
                    Ok((indexes, used)) => {
                        this.unmeasured = used.as_ref().err().map(|why| why.clone().into());
                        this.used = used.unwrap_or_default();
                        this.show(indexes, window, cx);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn show(&mut self, indexes: Vec<Index>, window: &mut Window, cx: &mut Context<Self>) {
        let row = |index: &Index| {
            let used = self.used.get(&index.name);
            let uses = used.and_then(|used| used.uses);
            vec![
                index.name.clone(),
                index.keys.clone(),
                uses.map(|uses| uses.to_string()).unwrap_or_default(),
                used.map(|used| bytes(used.size)).unwrap_or_default(),
                properties(index).join(", "),
            ]
        };
        let page = Page {
            columns: [t("Name"), t("Keys"), t("Uses"), t("Size"), t("Properties")]
                .map(String::from)
                .into(),
            rows: indexes.iter().map(row).collect(),
            documents: Vec::new(),
            more: false,
        };
        let widths = [200., 200., 64., 78., 300.];
        let table = cx.new(|cx| {
            TableState::new(Documents::new(page).widths(&widths), window, cx).sortable(false)
        });
        let select = cx.subscribe_in(&table, window, |this, _, event, window, cx| {
            if let TableEvent::SelectRow(row) = event
                && let Some(index) = this.indexes.get(*row)
            {
                let name = index.name.clone();
                this.change(window, cx, move |this, window, cx| {
                    this.choose(name.clone().into(), window, cx)
                });
            }
        });
        self.table = Some((table, select));
        self.indexes = indexes;
        if matches!(&self.beside, Some(Beside::Chosen { .. })) && self.chosen().is_none() {
            self.beside = None;
        }
    }

    fn chosen(&self) -> Option<&Index> {
        let Some(Beside::Chosen { name, .. }) = &self.beside else {
            return None;
        };
        self.indexes.iter().find(|index| index.name == **name)
    }

    /// Goes on with `then`, which leaves what is beside the list.
    fn change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let unsaved = self.is_changed(cx);
        unless_unsaved(self, unsaved, window, cx, move |this, window, cx| {
            // A write that has begun is seen through.
            if this.writing.is_none() {
                this.error = None;
                then(this, window, cx);
                cx.notify();
            }
        });
    }

    fn choose(&mut self, name: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let typed = cx.new(|cx| InputState::new(window, cx).placeholder(name.clone()));
        let enter = cx.subscribe_in(&typed, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.drop_chosen(window, cx);
            }
            // The button waits for the right name.
            cx.notify();
        });
        self.beside = Some(Beside::Chosen {
            name,
            typed,
            _enter: enter,
        });
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .soft_wrap(false)
                .default_value(NEW_INDEX);
            editor.set_highlighter_factory(highlight::factory(), cx);
            editor
        });
        let enter = cx.subscribe_in(&editor, window, |this, _, event, window, cx| {
            if matches!(
                event,
                InputEvent::PressEnter {
                    secondary: true,
                    ..
                }
            ) {
                this.create(window, cx);
            }
        });
        self.beside = Some(Beside::New {
            editor,
            _enter: enter,
        });
    }

    /// Runs `work`, which gives the name of the index to show next.
    fn write(
        &mut self,
        work: impl Future<Output = Result<String, String>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.writing.is_some() {
            return;
        }
        let work = engine::run(work);
        self.error = None;
        self.writing = Some(cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| {
                this.writing = None;
                match done {
                    Ok(name) => this.choose(name.into(), window, cx),
                    Err(error) => this.error = Some(error.into()),
                }
                this.read(window, cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Beside::New { editor, .. }) = &self.beside else {
            return;
        };
        let (place, text) = (self.place.clone(), editor.read(cx).value().to_string());
        let work = async move {
            let (database, collection) = (&place.database, &place.collection);
            place
                .connection
                .create_index(database, collection, &text)
                .await
        };
        self.write(work, window, cx);
    }

    fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.chosen() else { return };
        let (place, name, hidden) = (self.place.clone(), index.name.clone(), !index.hidden);
        let work = async move {
            let (database, collection) = (&place.database, &place.collection);
            let hide = place
                .connection
                .hide_index(database, collection, &name, hidden);
            hide.await.map(|()| name)
        };
        self.write(work, window, cx);
    }

    fn can_drop(&self, cx: &App) -> bool {
        self.writing.is_none()
            && matches!(&self.beside, Some(Beside::Chosen { name, typed, .. }) if typed.read(cx).value() == *name)
    }

    fn drop_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_drop(cx) {
            return;
        }
        let Some(index) = self.chosen() else { return };
        let (place, name) = (self.place.clone(), index.name.clone());
        let work = async move {
            let (database, collection) = (&place.database, &place.collection);
            let dropped = place.connection.drop_index(database, collection, &name);
            dropped.await.map(|()| name)
        };
        self.write(work, window, cx);
    }

    fn summary(&self) -> SharedString {
        if self.table.is_none() {
            return if self.error.is_some() {
                ""
            } else {
                t("Reading indexes")
            }
            .into();
        }
        let count = match self.indexes.len() {
            1 => t("1 index").to_string(),
            count => tf("{count} indexes", &[("count", &count.to_string())]),
        };
        if self.used.is_empty() {
            return count.into();
        }
        let size = self.used.values().map(|used| used.size).sum();
        // The first day all of them were counted.
        match self
            .used
            .values()
            .filter_map(|used| used.since.as_ref())
            .max()
        {
            Some(since) => {
                let values = [("count", &*count), ("size", &bytes(size)), ("since", since)];
                tf("{count}, {size}. Uses since {since}", &values).into()
            }
            None => format!("{count}, {}", bytes(size)).into(),
        }
    }

    fn render_beside(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let mono = cx.theme().mono_font_family.clone();
        let muted = cx.theme().muted_foreground;
        let writing = self.writing.is_some();
        let error = self.error.as_ref().map(|error| alert("index-error", error));
        let head = |name: SharedString| {
            bar(cx).justify_between().child(title(name)).child(
                Button::new("close-index")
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
        let foot = || {
            h_flex()
                .h(px(52.))
                .flex_none()
                .px(px(16.))
                .gap(px(8.))
                .justify_end()
                .border_t_1()
                .border_color(cx.theme().border)
        };
        let (index, typed) = match self.beside.as_ref()? {
            Beside::New { editor, .. } => {
                let hint = t(
                    "Add a name, unique: true or other options beside the key. Without a name, one is made from the keys.",
                );
                return Some(
                    panel(cx)
                        .size_full()
                        .child(head(t("New index").into()))
                        .child(div().flex_none().p(px(16.)).text_color(muted).child(hint))
                        .child(
                            div()
                                .id("new-index")
                                .test_support()
                                .flex_1()
                                .min_h_0()
                                .child(
                                    Editor::new(editor)
                                        .readonly(writing)
                                        .bordered(false)
                                        .aria_label(t("New index"))
                                        .font_family(mono)
                                        .h(relative(1.)),
                                ),
                        )
                        .children(error.map(|error| div().flex_none().p(px(16.)).child(error)))
                        .child(
                            foot().child(
                                Button::new("create-index")
                                    .primary()
                                    .label(t("Create index"))
                                    .loading(writing)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.create(window, cx)),
                                    ),
                            ),
                        )
                        .into_any_element(),
                );
            }
            Beside::Chosen { typed, .. } => (self.chosen()?, typed),
        };
        let mut label = vec![index.name.clone(), index.keys.clone()];
        label.extend(properties(index));
        let unused = self
            .used
            .get(&index.name)
            .filter(|used| used.uses == Some(0));
        let unused = unused.and_then(|used| used.since.as_ref());
        // These do their work without a query.
        let unused = unused.filter(|_| !index.works_alone);
        let can_change = self.place.may_shape() && index.name != "_id_";
        // A server has no way to.
        let can_hide = !self.place.connection.is_shared();
        Some(
            panel(cx)
                .size_full()
                .child(head(index.name.clone().into()))
                .child(
                    v_flex()
                        .id("index-details")
                        .role(Role::Group)
                        .aria_label(label.join(", "))
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(16.))
                        .gap(px(12.))
                        .children(unused.map(|since| {
                            let text = tf("No query has used this index since {since}.", &[("since", since)]);
                            let text: SharedString = match can_hide {
                                true => format!("{text} {}", t("Before you drop it, hide it for a while to check that nothing slows down.")),
                                false => text,
                            }.into();
                            div()
                                .id("index-unused")
                                .role(Role::Status)
                                .aria_label(text.clone())
                                .test_support()
                                .child(text)
                        }))
                        .child(div().font_family(mono.clone()).text_size(px(12.5)).child(index.text.clone())),
                )
                .children(error.map(|error| div().flex_none().p(px(16.)).child(error)))
                .when(can_change, |this| {
                    this.child(
                        v_flex()
                            .flex_none()
                            .p(px(16.))
                            .gap(px(6.))
                            .child(tf("To drop it, type {name}.", &[("name", &index.name)]))
                            .child(
                                Input::new(typed)
                                    .id("confirm-index")
                                    .aria_label(t("Index name"))
                                    .font_family(mono),
                            ),
                    )
                    .child(
                        foot()
                            .when(can_hide, |this| {
                                this.child(
                                    Button::new("hide-index")
                                        .outline()
                                        .label(if index.hidden { t("Show to queries") } else { t("Hide from queries") })
                                        .disabled(writing)
                                        .on_click(cx.listener(|this, _, window, cx| this.hide(window, cx))),
                                )
                            })
                            .child(
                                Button::new("drop-index")
                                    .danger()
                                    .label(t("Drop index"))
                                    .loading(writing)
                                    .disabled(!self.can_drop(cx))
                                    .on_click(cx.listener(|this, _, window, cx| this.drop_chosen(window, cx))),
                            ),
                    )
                })
                .into_any_element(),
        )
    }
}

impl Render for IndexesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = self.summary();
        let alone = self.beside.is_none();
        let failed = self.error.as_ref().filter(|_| alone);
        let list = panel(cx)
            .flex_1()
            .min_w_0()
            .child(
                bar(cx)
                    .justify_between()
                    .child(title(tf(
                        "Indexes on {place}",
                        &[("place", &self.place.to_string())],
                    )))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(8.))
                            .child(
                                Button::new("show-documents")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Table2)
                                    .label(t("Documents"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.change(window, cx, |_, _, cx| cx.emit(Closed))
                                    })),
                            )
                            .when(self.place.may_shape(), |this| {
                                this.child(
                                    Button::new("add-index")
                                        .outline()
                                        .small()
                                        .icon(IconName::Plus)
                                        .label(t("New index"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.change(window, cx, Self::add)
                                        })),
                                )
                            }),
                    ),
            )
            .children(failed.map(|error| div().p(px(16.)).child(alert("indexes-error", error))))
            .children(self.unmeasured.as_ref().map(|why| {
                let why = tf("Sizes and uses are not available. {why}", &[("why", why)]);
                div()
                    .p(px(16.))
                    .child(alert("indexes-unmeasured", &why.into()))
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
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .id("indexes-summary")
                            .role(Role::Status)
                            .aria_label(summary.clone())
                            .test_support()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    ),
            );
        h_flex().size_full().gap(px(8.)).child(list).children(
            self.render_beside(cx)
                .map(|beside| div().w(px(420.)).flex_none().h_full().child(beside)),
        )
    }
}
