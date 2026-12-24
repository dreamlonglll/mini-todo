//! 保存逻辑（§3.8）：防重入、新建 / 更新、完成 / 重新打开、暂存子任务落库。
//!
//! 表单 → 请求的规则在 core `todo_form`（与手机版共用）：编辑已有待办时与加载时的整张表单（`EditorWindow::loaded`）比较，
//! 只提交改过的字段——窗口开着时同步 / 提醒 / 别的窗口改了别的字段，不会被这里的旧值盖掉；什么都没改就不写库、直接关窗。
//!
//! 「完成任务」/「重新打开」：有未保存的修改时先走「保存」的同一条路径，都存好了再改完成状态、关窗（[`complete_step`]）；任何一步失败都
//! 留在窗口里、不改完成状态。
//!
//! 所有写操作走 [`AppState`]（同进程），主窗口的本地副本随之更新；失败提示 `{前缀}：{详情}`。

use gpui_kit::{App, AsyncWindowContext, Context, WeakEntity, Window};
use mini_todo_core::db::{CreateSubTaskRequest, Todo, UpdateSubTaskRequest, UpdateTodoRequest};
use mini_todo_core::todo_form::{self, TodoForm, empty_update};

use super::{EditorWindow, Load};
use crate::services::notice;
use crate::state::AppState;
use crate::ui::message::{self, MessageKind};

/// 点「完成任务」/「重新打开」之后先做什么
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompleteStep {
    /// 没有未保存的修改：只改完成状态
    SetOnly,
    /// 先存下来
    SaveFirst,
    /// 有修改，但标题是空的、存不了
    NeedTitle,
}

fn complete_step(needs_save: bool, title: &str) -> CompleteStep {
    if !needs_save {
        CompleteStep::SetOnly
    } else if title.trim().is_empty() {
        CompleteStep::NeedTitle
    } else {
        CompleteStep::SaveFirst
    }
}

fn completed_request(completed: bool) -> UpdateTodoRequest {
    UpdateTodoRequest {
        completed: Some(completed),
        ..empty_update()
    }
}

/// 改完成状态失败的提示
fn complete_failed(completed: bool) -> &'static str {
    if completed {
        "标记完成失败"
    } else {
        "重新打开失败"
    }
}

/// 先保存再改完成状态、都成功后的提示
fn saved_and_completed(completed: bool) -> &'static str {
    if completed {
        "修改已保存，待办已完成"
    } else {
        "修改已保存，待办已重新打开"
    }
}

impl EditorWindow {
    /// 现在的整张表单
    pub(super) fn form_values(&self, cx: &App) -> TodoForm {
        let mut repeat_weekdays: Vec<i32> =
            self.repeat_weekdays.iter().map(|d| i32::from(*d)).collect();
        // 点选的先后不算修改
        repeat_weekdays.sort_unstable();
        TodoForm {
            title: self.title.read(cx).value().to_string(),
            description: self.description_value(cx),
            color: self.color.clone(),
            quadrant: self.quadrant,
            list_id: self.list_id,
            notify_at: self.form_notify_at(cx),
            notify_before: if self.is_custom_notify_before {
                self.custom_before(cx)
            } else {
                self.notify_before
            },
            start_time: self.form_start_time(cx),
            end_time: self.form_end_time(cx),
            repeat_enabled: self.repeat_enabled,
            repeat_type: self.repeat_type.as_str().to_string(),
            repeat_interval: self.repeat_interval_value(cx),
            repeat_weekdays,
            repeat_month_day: self.repeat_month_day_value(cx),
        }
    }

    /// 旧 `handleSave()`（防重入；空标题静默忽略；标题不 trim 原样提交）
    pub(super) fn handle_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if self.title.read(cx).value().trim().is_empty() {
            return;
        }
        self.commit_typed(window, cx);
        self.saving = true;
        cx.notify();
        match self.todo_id {
            Some(id) => self.save_existing(id, None, window, cx),
            None => self.save_new(window, cx),
        }
    }

    fn finish_saving(this: &WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        let _ = this.update(cx, |this, cx| {
            this.saving = false;
            this.updating_complete = false;
            cx.notify();
        });
    }

    /// 旧 `saveNewTodo()`
    fn save_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.form_values(cx);
        let request = match todo_form::create_request(&form) {
            Ok(request) => request,
            Err(e) => {
                self.saving = false;
                message::error_with(window, cx, "创建待办失败", &e);
                cx.notify();
                return;
            }
        };
        let state = AppState::global(cx);
        let task = state.update(cx, |state, cx| state.create_todo(request, cx));
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
            let mut created = match task.await {
                Ok(todo) => todo,
                Err(e) => {
                    let _ = this.update_in(cx, |_, window, cx| {
                        message::error_with(window, cx, "创建待办失败", &e)
                    });
                    Self::finish_saving(&this, cx);
                    return;
                }
            };
            let mut ok = true;
            // create_todo 不接受重复字段：再 update 一次。后续步骤失败、原地切成编辑态时，「加载时的值」是已经写进去的那些
            let mut saved = todo_form::as_created(&form);
            if let Some(request) = todo_form::changes(&saved, &form) {
                let id = created.id;
                let task = cx.update(|_, cx| {
                    AppState::global(cx).update(cx, |state, cx| state.update_todo(id, request, cx))
                });
                if let Ok(task) = task {
                    match task.await {
                        Ok(updated) => {
                            created = updated;
                            saved = form;
                        }
                        Err(e) => {
                            ok = false;
                            let _ = this.update_in(cx, |_, window, cx| {
                                message::error_with(
                                    window,
                                    cx,
                                    "待办已创建，但重复提醒未保存，请点击「保存」重试",
                                    &e,
                                )
                            });
                        }
                    }
                }
            }
            if ok {
                ok = Self::flush_pending(&this, created.id, cx).await;
            }
            if !ok {
                // 窗口留着并变成"编辑待办"，再点保存走更新分支、不会重复建待办
                let _ = this.update_in(cx, |this, window, cx| {
                    this.enter_edit_state(created, saved);
                    this.load_todo(Load::Refresh, window, cx);
                });
                Self::finish_saving(&this, cx);
                return;
            }
            let _ = this.update_in(cx, |_, window, cx| {
                message::success(window, cx, "待办已创建");
                crate::platform::remove_window(window, cx);
            });
        })
        .detach();
    }

    /// 旧 `saveExistingTodo(id)`。`then_complete`：都存好之后再把完成状态改成它（「完成任务」/「重新打开」）
    fn save_existing(
        &mut self,
        id: i64,
        then_complete: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = self.form_values(cx);
        // 什么都没改：不写库（`None`），只把还没建成的暂存子任务补上
        let task = todo_form::changes(&self.loaded, &form).map(|request| {
            AppState::global(cx).update(cx, |state, cx| state.update_todo(id, request, cx))
        });
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
            if let Some(task) = task {
                match task.await {
                    Ok(updated) => {
                        let _ = this.update(cx, |this, _| this.enter_edit_state(updated, form));
                    }
                    Err(e) => {
                        let _ = this.update_in(cx, |_, window, cx| {
                            message::error_with(window, cx, "保存待办失败", &e)
                        });
                        Self::finish_saving(&this, cx);
                        return;
                    }
                }
            }
            let has_pending = this
                .update(cx, |this, cx| this.has_pending_subtasks(cx))
                .unwrap_or(false);
            if has_pending && !Self::flush_pending(&this, id, cx).await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.load_todo(Load::Refresh, window, cx)
                });
                Self::finish_saving(&this, cx);
                return;
            }
            let Some(completed) = then_complete else {
                let _ = this.update_in(cx, |_, window, cx| {
                    message::success(window, cx, "待办已保存");
                    crate::platform::remove_window(window, cx);
                });
                return;
            };
            let Ok(task) = cx.update(|_, cx| {
                AppState::global(cx).update(cx, |state, cx| {
                    state.update_todo(id, completed_request(completed), cx)
                })
            }) else {
                return;
            };
            if let Err(e) = task.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    let prefix = format!("修改已保存，但{}", complete_failed(completed));
                    message::error_with(window, cx, &prefix, &e);
                    this.load_todo(Load::Refresh, window, cx);
                });
                Self::finish_saving(&this, cx);
                return;
            }
            let _ = this.update_in(cx, |_, window, cx| {
                // 本窗口马上关掉，提示要显示在清单 / 日历窗口里才看得见
                notice::show(cx, MessageKind::Success, saved_and_completed(completed));
                crate::platform::remove_window(window, cx);
            });
        })
        .detach();
    }

    /// 旧 `flushPendingSubtasks(parentId)`：按顺序逐个创建，成功一个移除一个，失败即停（剩下的下次保存重试）。
    /// 「添加子任务」框里键入了还没回车的也算一条，排在最后
    async fn flush_pending(
        this: &WeakEntity<Self>,
        parent_id: i64,
        cx: &mut AsyncWindowContext,
    ) -> bool {
        let Ok(pending) = this.update_in(cx, |this, window, cx| {
            this.stash_typed_subtask(window, cx);
            this.drafts.read(cx).items.clone()
        }) else {
            return false;
        };
        for draft in pending {
            let request = CreateSubTaskRequest {
                parent_id,
                title: draft.title.clone(),
                content: draft
                    .content
                    .as_deref()
                    .filter(|c| !c.is_empty())
                    .map(crate::util::image_ref::to_storage_markdown),
            };
            let task = cx.update(|_, cx| {
                AppState::global(cx).update(cx, |state, cx| state.create_subtask(request, cx))
            });
            let Ok(task) = task else {
                return false;
            };
            match task.await {
                Ok(created) => {
                    let _ = this.update(cx, |this, cx| {
                        this.drafts.update(cx, |drafts, cx| {
                            drafts.remove(draft.id);
                            cx.notify();
                        })
                    });
                    if draft.completed {
                        let request = UpdateSubTaskRequest {
                            title: None,
                            content: None,
                            completed: Some(true),
                            sort_order: None,
                        };
                        let task = cx.update(|_, cx| {
                            AppState::global(cx).update(cx, |state, cx| {
                                state.update_subtask(created.id, request, cx)
                            })
                        });
                        if let Ok(task) = task
                            && let Err(e) = task.await
                        {
                            log::error!("[editor] 暂存子任务完成态保存失败: {e}");
                        }
                    }
                }
                Err(e) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        let remaining = this.drafts.read(cx).items.len();
                        message::error_with(
                            window,
                            cx,
                            &format!("{remaining} 个子任务未能创建，请点击「保存」重试"),
                            &e,
                        );
                    });
                    return false;
                }
            }
        }
        true
    }

    /// 旧 `updateTodoCompleted(completed)`：没有未保存的修改时只提交 `completed`，成功后关窗（无提示）；有就先保存
    pub(super) fn update_todo_completed(
        &mut self,
        completed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.todo_id else {
            return;
        };
        if self.saving
            || self.updating_complete
            || self.todo.as_ref().is_some_and(|t| t.completed == completed)
        {
            return;
        }
        self.commit_typed(window, cx);
        let needs_save = !self.is_view_mode && self.needs_save(cx);
        match complete_step(needs_save, &self.title.read(cx).value()) {
            CompleteStep::SetOnly => self.set_completed(id, completed, window, cx),
            CompleteStep::SaveFirst => {
                self.saving = true;
                self.updating_complete = true;
                cx.notify();
                self.save_existing(id, Some(completed), window, cx);
            }
            CompleteStep::NeedTitle => {
                message::warning(window, cx, "标题不能为空，请先填写标题再保存修改");
            }
        }
    }

    fn set_completed(
        &mut self,
        id: i64,
        completed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.updating_complete = true;
        cx.notify();
        let request = completed_request(completed);
        let task = AppState::global(cx).update(cx, |state, cx| state.update_todo(id, request, cx));
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
            let result: Result<Todo, String> = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.updating_complete = false;
                match result {
                    Ok(_) => crate::platform::remove_window(window, cx),
                    Err(e) => message::error_with(window, cx, complete_failed(completed), &e),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completing_saves_unsaved_edits_first() {
        assert_eq!(complete_step(false, "周报"), CompleteStep::SetOnly);
        assert_eq!(complete_step(true, "周报"), CompleteStep::SaveFirst);
        // 标题清空了：存不了，也不能只标完成、把别的修改丢掉
        assert_eq!(complete_step(true, "  "), CompleteStep::NeedTitle);
    }
}
