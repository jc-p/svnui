//! 后台任务异常只影响当前请求；通过原有完成消息执行对应的 UI 收尾。

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::Sender;

use super::BgDone;
use crate::domain::Error;

/// 不把 panic 载荷写进通知，它可能含路径或请求数据。写操作不自动重试。
pub(super) fn background_error() -> Error {
    Error::Explained {
        summary: "后台任务异常退出".into(),
        detail: "请先核验工作副本和仓库中的实际结果，再决定是否重试；提交草稿会保留。".into(),
    }
}

pub(super) fn spawn_background(
    tx: Sender<BgDone>,
    failure: BgDone,
    task: impl FnOnce() + Send + 'static,
) {
    std::thread::spawn(move || {
        // 闭包只拥有请求参数，不借用 App；异常后由主线程按任务类型收尾。
        if catch_unwind(AssertUnwindSafe(task)).is_err() {
            let _ = tx.send(failure);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn panic_produces_the_tasks_failure_message() {
        let (tx, rx) = channel();
        spawn_background(tx, BgDone::Checkout(Err(background_error())), || {
            panic!("injected panic payload");
        });
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            BgDone::Checkout(Err(error)) => {
                assert!(error.to_string().contains("后台任务异常退出"));
                assert!(!error.to_string().contains("injected panic payload"));
            }
            _ => panic!("必须按原任务的失败消息收尾"),
        }
        assert!(rx.recv().is_err(), "不能发送重复的完成消息");
    }

    #[test]
    fn successful_task_does_not_emit_a_failure() {
        let (tx, rx) = channel();
        let result_tx = tx.clone();
        spawn_background(tx, BgDone::Msg(Err(background_error())), move || {
            result_tx.send(BgDone::Msg(Ok("完成".into()))).unwrap();
        });
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            BgDone::Msg(Ok(_))
        ));
        assert!(rx.recv().is_err());
    }

    #[test]
    fn progress_before_panic_is_followed_by_a_failure() {
        let (tx, rx) = channel();
        let progress_tx = tx.clone();
        spawn_background(tx, BgDone::Checkout(Err(background_error())), move || {
            progress_tx
                .send(BgDone::CheckoutProgress(1, "a.txt".into()))
                .unwrap();
            panic!("injected checkout panic");
        });
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            BgDone::CheckoutProgress(1, _)
        ));
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            BgDone::Checkout(Err(_))
        ));
    }
}
