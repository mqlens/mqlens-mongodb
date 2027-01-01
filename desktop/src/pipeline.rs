//! An aggregation pipeline on one collection: its text, a look into each
//! stage, and the results.

use crate::document::Place;
use crate::engine;
use crate::highlight;
use crate::language::{t, tf};
use crate::results::{Results, json};
use crate::tasks::documents;
use crate::workspace::{alert, bar, beside, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, IntoElement, Role, SharedString, Subscription,
    Task, Window, div, px, relative,
};
use mqlens_core::connect::Page;
use mqlens_core::pipeline::{Pipeline, Target};

const NEW_PIPELINE: &str = "[\n  { $match: {  } }\n]";

pub struct PipelineView {
    place: Place,
    text: Entity<EditorState>,
    /// What is typed, while it can be read.
    typed: Option<Pipeline>,
    results: Entity<Results>,
    summary: SharedString,
    error: Option<SharedString>,
    running: Option<Task<()>>,
    /// Whether what runs is a write, which is seen through.
    writing: bool,
    beside: Option<Beside>,
    _typing: Subscription,
    _viewing: Subscription,
}

enum Beside {
    Look(Look),
    /// A pipeline that writes, until it is confirmed.
    Write {
        pipeline: Pipeline,
        to: Target,
        name: Entity<InputState>,
        _typing: Subscription,
    },
}

/// What goes into a stage and what comes out.
struct Look {
    stage: usize,
    pipeline: Pipeline,
    sides: Option<[Side; 2]>,
    _reading: Task<()>,
}

type Side = Result<(SharedString, Entity<EditorState>), SharedString>;

pub enum PipelineEvent {
    /// To go back to the documents.
    Closed,
    /// To make a view of this pipeline.
    Save(String),
    Export(Pipeline),
}

impl EventEmitter<PipelineEvent> for PipelineView {}

impl PipelineView {
    pub fn new(place: Place, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| {
            let mut text = EditorState::new(window, cx)
                .soft_wrap(false)
                .default_value(NEW_PIPELINE);
            text.set_highlighter_factory(highlight::factory(), cx);
            text
        });
        let typing = cx.subscribe_in(&text, window, |this, text, event, window, cx| match event {
            InputEvent::Change => {
                this.typed = Pipeline::read(&text.read(cx).value()).ok();
                // Nothing but what is typed can be confirmed.
                if let Some(Beside::Write { pipeline, .. }) = &this.beside
                    && this.typed.as_ref() != Some(pipeline)
                    && !this.writing
                {
                    this.beside = None;
                }
                cx.notify();
            }
            InputEvent::PressEnter {
                secondary: true, ..
            } => this.run(window, cx),
            _ => {}
        });
        let results =
            cx.new(|_| Results::new(tf("Results from {place}", &[("place", &place.to_string())])));
        Self {
            place,
            typed: Pipeline::read(NEW_PIPELINE).ok(),
            text,
            _viewing: cx.observe(&results, |_, _, cx| cx.notify()),
            results,
            summary: "".into(),
            error: None,
            running: None,
            writing: false,
            beside: None,
            _typing: typing,
        }
    }

    pub fn is_changed(&self, cx: &App) -> bool {
        self.writing || self.text.read(cx).value() != NEW_PIPELINE
    }

    /// Whether something is open beside the results.
    pub fn has_beside(&self) -> bool {
        self.beside.is_some()
    }

    /// Replaces what is typed, which undo brings back.
    pub fn insert(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writing {
            self.beside = None;
            self.text
                .update(cx, |typed, cx| typed.replace_all(text, window, cx));
        }
    }

    /// Runs what is typed, or asks first if it writes.
    pub fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        self.error = None;
        cx.notify();
        let pipeline = match Pipeline::read(&self.text.read(cx).value()) {
            Ok(pipeline) => pipeline,
            Err(error) => {
                self.error = Some(error.into());
                return;
            }
        };
        match pipeline.writes() {
            // The engine says why it may not.
            Some(to) if !self.place.connection.is_read_only() => {
                let expected = expected(&to);
                let name = cx.new(|cx| InputState::new(window, cx).placeholder(expected));
                let typing = cx.subscribe_in(&name, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.write(window, cx);
                    }
                    // The button waits for the right name.
                    cx.notify();
                });
                self.beside = Some(Beside::Write {
                    pipeline,
                    to,
                    name,
                    _typing: typing,
                });
            }
            _ => self.start(pipeline, None, window, cx),
        }
    }

    /// Whether the name was typed, where the connection asks for it.
    fn can_write(&self, cx: &App) -> bool {
        let Some(Beside::Write { to, name, .. }) = &self.beside else {
            return false;
        };
        let asks = self.place.connection.asks_for_name();
        !self.writing && (!asks || name.read(cx).value() == expected(to))
    }

    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_write(cx) {
            return;
        }
        if let Some(Beside::Write { pipeline, to, .. }) = &self.beside {
            let to = self.name_of(to);
            self.start(pipeline.clone(), Some(to), window, cx);
        }
    }

    /// Runs `pipeline`, which was confirmed if it writes `to` somewhere.
    fn start(
        &mut self,
        pipeline: Pipeline,
        to: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (place, confirmed) = (self.place.clone(), to.is_some());
        let work = engine::run(async move {
            let (database, collection) = (&place.database, &place.collection);
            let run = place
                .connection
                .aggregate(database, collection, &pipeline, confirmed);
            run.await
        });
        self.error = None;
        self.writing = confirmed;
        self.summary = t("Running the pipeline").into();
        self.running = Some(cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| {
                this.running = None;
                this.writing = false;
                this.summary = "".into();
                match done {
                    Ok(page) => {
                        this.summary = match (&to, page.documents.len(), page.more) {
                            (Some(to), ..) => {
                                tf("The results were written to {place}", &[("place", to)])
                            }
                            (_, 0, _) => t("No results").into(),
                            (_, 1, _) => t("1 result").into(),
                            (_, count, false) => {
                                tf("{count} results", &[("count", &count.to_string())])
                            }
                            (_, count, true) => tf(
                                "The first {count} results, there are more",
                                &[("count", &count.to_string())],
                            ),
                        }
                        .into();
                        if to.is_some() {
                            this.beside = None;
                            this.results.update(cx, |results, cx| results.clear(cx));
                        } else {
                            this.results
                                .update(cx, |results, cx| results.show(page, 0, window, cx));
                        }
                    }
                    Err(error) => {
                        this.error = Some(error.into());
                        this.results.update(cx, |results, cx| results.clear(cx));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn look(&mut self, stage: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pipeline) = self.typed.clone().filter(|_| !self.writing) else {
            return;
        };
        let (place, looked_at) = (self.place.clone(), pipeline.clone());
        let read = engine::run(async move {
            let (database, collection) = (&place.database, &place.collection);
            let look = |count| {
                place
                    .connection
                    .preview(database, collection, &pipeline, count)
            };
            Ok((look(stage).await, look(stage + 1).await))
        });
        let reading = cx.spawn_in(window, async move |this, cx| {
            let read: Result<_, String> = read.await;
            this.update_in(cx, |this, window, cx| {
                let Some(Beside::Look(look)) = &mut this.beside else {
                    return;
                };
                let mut side = |page: Result<Page, String>| -> Side {
                    let page = page?;
                    let count = match page.documents.len() {
                        count if page.more => tf(
                            "the first {count} documents",
                            &[("count", &count.to_string())],
                        ),
                        count => documents(count as u64),
                    };
                    Ok((count.into(), json(&page.documents, window, cx)))
                };
                look.sides = Some(match read {
                    Ok((before, after)) => [side(before), side(after)],
                    Err(error) => [side(Err(error.clone())), side(Err(error))],
                });
                cx.notify();
            })
            .ok();
        });
        self.beside = Some(Beside::Look(Look {
            stage,
            pipeline: looked_at,
            sides: None,
            _reading: reading,
        }));
        cx.notify();
    }

    fn name_of(&self, to: &Target) -> String {
        let database = to.database.as_ref().unwrap_or(&self.place.database);
        match &to.collection {
            Some(collection) => format!("{database}.{collection}"),
            None => t("the place it names").into(),
        }
    }

    fn render_text(&self, cx: &Context<Self>) -> impl IntoElement {
        let looked_at = match &self.beside {
            Some(Beside::Look(look)) => Some(look.stage),
            _ => None,
        };
        let stages = self.typed.as_ref().map(Pipeline::stages);
        let stages = stages.unwrap_or_default().into_iter().enumerate();
        v_flex()
            .flex_none()
            .child(
                div().id("pipeline").test_support().h(px(200.)).child(
                    Editor::new(&self.text)
                        .readonly(self.writing)
                        .bordered(false)
                        .aria_label(t("Pipeline"))
                        .font_family(cx.theme().mono_font_family.clone())
                        .h(relative(1.)),
                ),
            )
            .child(
                h_flex()
                    .p(px(16.))
                    .gap(px(10.))
                    .items_start()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .flex_wrap()
                            .gap(px(6.))
                            .children(stages.map(|(ix, name)| {
                                Button::new(("stage", ix))
                                    .outline()
                                    .small()
                                    .label(format!("{} {name}", ix + 1))
                                    .accessibility_label(tf(
                                        "Look at stage {number}, {name}",
                                        &[("number", &(ix + 1).to_string()), ("name", name)],
                                    ))
                                    .tooltip(t("See what goes in and what comes out"))
                                    .selected(looked_at == Some(ix))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.look(ix, window, cx)
                                    }))
                            })),
                    )
                    .children(
                        self.typed
                            .clone()
                            .filter(|typed| typed.writes().is_none())
                            .map(|typed| {
                                Button::new("export-pipeline")
                                    .outline()
                                    .icon(IconName::Download)
                                    .label(t("Export"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(PipelineEvent::Export(typed.clone()))
                                    }))
                            }),
                    )
                    .when(self.place.connection.may_shape(), |this| {
                        this.child(
                            Button::new("save-view")
                                .outline()
                                .icon(IconName::Eye)
                                .label(t("Save as view"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let text = this.text.read(cx).value().to_string();
                                    cx.emit(PipelineEvent::Save(text));
                                })),
                        )
                    })
                    .child(
                        Button::new("run-pipeline")
                            .primary()
                            .icon(IconName::Play)
                            .label(t("Run"))
                            .loading(self.running.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                    ),
            )
            .children(self.error.as_ref().map(|error| {
                div()
                    .px(px(16.))
                    .py(px(10.))
                    .child(alert("pipeline-error", error))
            }))
    }

    fn render_beside(&self, beside: &Beside, cx: &Context<Self>) -> AnyElement {
        let head = |name: String| {
            bar(cx).justify_between().child(title(name)).child(
                Button::new("close-beside")
                    .ghost()
                    .small()
                    .icon(IconName::X)
                    .accessibility_label(t("Close"))
                    .tooltip(t("Close"))
                    .disabled(self.writing)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.beside = None;
                        cx.notify();
                    })),
            )
        };
        match beside {
            Beside::Look(look) => self.render_look(look, head, cx),
            Beside::Write {
                pipeline, to, name, ..
            } => {
                let (into, expected) = (self.name_of(to), expected(to));
                let what: SharedString = if pipeline.stages().contains(&"$out") {
                    tf(
                        "This replaces everything in {place} with the results.",
                        &[("place", &into)],
                    )
                } else {
                    tf("This merges the results into {place}.", &[("place", &into)])
                }
                .into();
                panel(cx)
                    .size_full()
                    .child(head(t("This pipeline writes").into()))
                    .child(
                        v_flex()
                            .flex_1()
                            .p(px(16.))
                            .gap(px(16.))
                            .child(
                                div()
                                    .id("write-target")
                                    .role(Role::Status)
                                    .aria_label(what.clone())
                                    .test_support()
                                    .child(what),
                            )
                            .when(self.place.connection.asks_for_name(), |this| {
                                this.child(
                                    v_flex()
                                        .gap(px(6.))
                                        .child(tf(
                                            "Type {name} to confirm.",
                                            &[("name", &expected)],
                                        ))
                                        .child(
                                            Input::new(name)
                                                .id("confirm-target")
                                                .aria_label(t("Where it writes"))
                                                .font_family(cx.theme().mono_font_family.clone()),
                                        ),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .h(px(52.))
                            .flex_none()
                            .px(px(16.))
                            .justify_end()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(
                                Button::new("write-pipeline")
                                    .danger()
                                    .label(t("Run pipeline"))
                                    .loading(self.writing)
                                    .disabled(!self.can_write(cx))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.write(window, cx)),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_look<E: IntoElement>(
        &self,
        look: &Look,
        head: impl Fn(String) -> E,
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let side = |id: &'static str, name: &str, side: Option<&Side>| {
            let said: SharedString = match side {
                None => tf("{name}, reading documents", &[("name", name)]).into(),
                Some(Ok((count, _))) => format!("{name}, {count}").into(),
                Some(Err(error)) => error.clone(),
            };
            let text = side.and_then(|side| side.as_ref().ok());
            v_flex()
                .flex_1()
                .min_h_0()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .id(id)
                        .role(Role::Status)
                        .aria_label(said.clone())
                        .test_support()
                        .px(px(16.))
                        .py(px(10.))
                        .text_color(muted)
                        .child(said),
                )
                .children(text.map(|(_, text)| {
                    div().flex_1().min_h_0().child(
                        Editor::new(text)
                            .readonly(true)
                            .bordered(false)
                            .aria_label(tf("{name} as JSON", &[("name", name)]))
                            .font_family(cx.theme().mono_font_family.clone())
                            .h(relative(1.)),
                    )
                }))
        };
        let stage = look.stage;
        let name = look.pipeline.stages()[stage].to_string();
        let stale = self.typed.as_ref() != Some(&look.pipeline);
        let hint: SharedString =
            t("The pipeline has changed since. Pick a stage to look again.").into();
        let sides = look.sides.as_ref();
        panel(cx)
            .size_full()
            .child(head(tf(
                "Stage {number}, {name}",
                &[("number", &(stage + 1).to_string()), ("name", &name)],
            )))
            .when(stale, |this| {
                this.child(
                    div()
                        .id("stage-stale")
                        .role(Role::Status)
                        .aria_label(hint.clone())
                        .test_support()
                        .flex_none()
                        .px(px(16.))
                        .pb(px(10.))
                        .child(hint),
                )
            })
            .child(side("stage-in", t("In"), sides.map(|sides| &sides[0])))
            .child(side("stage-out", t("Out"), sides.map(|sides| &sides[1])))
            .into_any_element()
    }
}

/// What is typed to confirm a write.
fn expected(to: &Target) -> SharedString {
    to.collection.clone().map_or("CONFIRM".into(), Into::into)
}

impl Render for PipelineView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let views = Results::render_views(&self.results, cx);
        let main = panel(cx)
            .flex_1()
            .min_w_0()
            .child(
                bar(cx)
                    .justify_between()
                    .child(title(tf(
                        "Aggregate {place}",
                        &[("place", &self.place.to_string())],
                    )))
                    .child(
                        h_flex().flex_none().gap(px(12.)).child(views).child(
                            Button::new("show-documents")
                                .ghost()
                                .small()
                                .icon(IconName::Table2)
                                .label(t("Documents"))
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(PipelineEvent::Closed)),
                                ),
                        ),
                    ),
            )
            .child(self.render_text(cx))
            .child(div().flex_1().min_h_0().child(self.results.clone()))
            .child(
                h_flex()
                    .h(px(42.))
                    .flex_none()
                    .px(px(16.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .id("pipeline-summary")
                            .role(Role::Status)
                            .aria_label(self.summary.clone())
                            .test_support()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.summary.clone()),
                    ),
            );
        let open = self.beside.as_ref();
        beside(main, open.map(|open| self.render_beside(open, cx)), window)
    }
}
