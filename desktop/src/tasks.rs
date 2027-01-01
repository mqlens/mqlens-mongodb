//! Work that goes on while the user does something else.

use crate::engine;
use crate::language::{t, tf};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    progress::Progress,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FontWeight, Global, IntoElement, Role, SharedString, Task, Window, div,
    px,
};
use std::path::PathBuf;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// All the work there was, the last one first.
#[derive(Default)]
pub struct Tasks {
    list: Vec<Job>,
    started: usize,
}

struct Shared(Entity<Tasks>);

impl Global for Shared {}

struct Job {
    id: usize,
    name: SharedString,
    /// How many documents are done.
    done: u64,
    /// How many there are, if that is known.
    total: Option<u64>,
    /// The file it makes, if it makes one.
    file: Option<PathBuf>,
    state: State,
}

pub enum State {
    /// Dropping this stops it.
    Running(#[allow(dead_code)] Task<()>),
    /// With what came of it.
    Finished(SharedString),
    Stopped,
    Failed(SharedString),
}

pub fn documents(count: u64) -> String {
    match count {
        1 => t("1 document").into(),
        _ => tf("{count} documents", &[("count", &count.to_string())]),
    }
}

impl Job {
    fn status(&self) -> SharedString {
        match (&self.state, self.total) {
            // A total may be an estimate.
            (State::Running(_), Some(total)) if total >= self.done => {
                let values = [
                    ("done", &*self.done.to_string()),
                    ("total", &documents(total)),
                ];
                tf("{done} of {total}", &values).into()
            }
            // What was written to a server stays there.
            (State::Stopped, _) if self.file.is_none() && self.done > 0 => {
                tf("Stopped after {count}", &[("count", &documents(self.done))]).into()
            }
            (State::Stopped, _) => t("Stopped").into(),
            (State::Finished(outcome), _) => outcome.clone(),
            (State::Failed(_), _) => t("Failed").into(),
            // A server that does it does not tell how far it is.
            _ if self.done == 0 => t("Running").into(),
            _ => documents(self.done).into(),
        }
    }
}

impl Tasks {
    pub fn all(cx: &mut App) -> Entity<Self> {
        if !cx.has_global::<Shared>() {
            let tasks = cx.new(|_| Self::default());
            cx.set_global(Shared(tasks));
        }
        cx.global::<Shared>().0.clone()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn running(&self) -> usize {
        let running = |job: &&Job| matches!(job.state, State::Running(_));
        self.list.iter().filter(running).count()
    }

    /// How the one numbered `id` stands, unless it is cleared away.
    pub fn state(&self, id: usize) -> Option<(&State, SharedString)> {
        let job = self.list.iter().find(|job| job.id == id)?;
        Some((&job.state, job.status()))
    }

    fn job(&mut self, id: usize) -> Option<&mut Job> {
        self.list.iter_mut().find(|job| job.id == id)
    }

    /// Starts `work`, which tells how many documents are done, and in the end
    /// what came of it. Returns its number.
    pub fn start<F: Future<Output = Result<String, String>> + Send + 'static>(
        &mut self,
        name: String,
        total: Option<u64>,
        file: Option<PathBuf>,
        cx: &mut Context<Self>,
        work: impl FnOnce(UnboundedSender<u64>) -> F,
    ) -> usize {
        let (tell, mut told) = unbounded_channel();
        let work = engine::run(work(tell));
        let id = self.started;
        self.started += 1;
        let running = cx.spawn(async move |this, cx| {
            // Ends with the work, which holds the other end.
            while let Some(done) = told.recv().await {
                this.update(cx, |this, cx| {
                    if let Some(job) = this.job(id) {
                        job.done = done;
                        cx.notify();
                    }
                })
                .ok();
            }
            let ended = work.await;
            this.update(cx, |this, cx| {
                if let Some(job) = this.job(id) {
                    job.state = match ended {
                        Ok(outcome) => State::Finished(outcome.into()),
                        Err(error) => State::Failed(error.into()),
                    };
                    cx.notify();
                }
            })
            .ok();
        });
        let job = Job {
            id,
            name: name.into(),
            done: 0,
            total,
            file,
            state: State::Running(running),
        };
        self.list.insert(0, job);
        cx.notify();
        id
    }

    fn stop(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(job) = self
            .job(id)
            .filter(|job| matches!(job.state, State::Running(_)))
        {
            job.state = State::Stopped;
            cx.notify();
        }
    }

    fn render_job(&self, job: &Job, cx: &Context<Self>) -> impl IntoElement + use<> {
        let id = job.id;
        let status = job.status();
        let file = job.file.as_ref().and_then(|file| file.file_name());
        let file = file.unwrap_or_default().to_string_lossy();
        let icon = match job.file {
            Some(_) => IconName::Download,
            None => IconName::Upload,
        };
        let label = format!("{}, {status}", job.name);
        let progress = matches!(job.state, State::Running(_)).then(|| {
            let part = job
                .total
                .map(|total| job.done as f32 * 100. / total.max(1) as f32);
            div().w(px(420.)).max_w_full().child(
                Progress::new(("task-progress", id))
                    .accessibility_label(job.name.clone())
                    .loading(part.is_none())
                    .value(part.unwrap_or_default().min(100.)),
            )
        });
        let action = match &job.state {
            State::Running(_) => Some(
                Button::new(("stop-task", id))
                    .label(t("Stop"))
                    .accessibility_label(tf("Stop {name}", &[("name", &job.name)]))
                    .on_click(cx.listener(move |this, _, _, cx| this.stop(id, cx))),
            ),
            State::Finished(_) => job.file.clone().map(|file| {
                Button::new(("show-file", id))
                    .label(t("Show file"))
                    .on_click(move |_, _, cx| cx.reveal_path(&file))
            }),
            _ => None,
        };
        let error = match &job.state {
            State::Failed(error) => Some(alert(("task-error", id), error)),
            _ => None,
        };
        v_flex()
            .id(("task", id))
            .role(Role::ListItem)
            .aria_label(label)
            .test_support()
            .flex_none()
            .px(px(16.))
            .py(px(12.))
            .gap(px(8.))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(
                        Icon::new(icon)
                            .with_size(px(16.))
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(job.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(file.into_owned()),
                    )
                    .child(
                        div()
                            .w(px(220.))
                            .text_color(cx.theme().muted_foreground)
                            .child(status),
                    )
                    .child(
                        h_flex()
                            .w(px(90.))
                            .justify_end()
                            .children(action.map(|action| action.outline().small())),
                    ),
            )
            .children(progress.map(|progress| div().pl(px(28.)).child(progress)))
            .children(error.map(|error| div().pl(px(28.)).child(error)))
    }
}

impl Render for Tasks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let finished = self.running() < self.list.len();
        panel(cx)
            .size_full()
            .child(
                bar(cx)
                    .justify_between()
                    .child(title(t("Tasks")))
                    .when(finished, |bar| {
                        bar.child(
                            Button::new("clear-tasks")
                                .ghost()
                                .small()
                                .label(t("Clear finished"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.list
                                        .retain(|job| matches!(job.state, State::Running(_)));
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                v_flex()
                    .id("tasks")
                    .role(Role::List)
                    .aria_label(t("Tasks"))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(self.list.iter().map(|job| self.render_job(job, cx)))
                    .when(self.list.is_empty(), |list| {
                        list.child(
                            div()
                                .p(px(16.))
                                .text_color(cx.theme().muted_foreground)
                                .child(t("Nothing is running.")),
                        )
                    }),
            )
    }
}
