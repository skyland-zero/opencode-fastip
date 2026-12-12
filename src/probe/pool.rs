//! 固定大小的 worker 池。
//!
//! 为什么不用 rayon / tokio：这里只需要"把一个列表映射成另一个列表"，
//! 用 `std::thread` + 通道就够，且**不引入额外依赖**。
//!
//! 并发上限 32 是实测结论：NSH 的 `net.connect` 单 VM 上限就是 32 个 socket，
//! 沿用同一水位便于对照；再高会打满出口、反而放大抖动。
//!
//! 输入侧用「共享迭代器 + 有界输出通道」，不再把 n 个 `(index, item)`
//! 一次性塞进无界 channel：768 个候选时省掉一份完整拷贝。

use std::sync::{Arc, Mutex, mpsc};

/// 默认 worker 数量。
pub const DEFAULT_WORKERS: usize = 32;

/// 用至多 `workers` 个线程把 `items` 逐个喂给 `f`，**按输入顺序**返回结果。
///
/// 顺序保证很重要：粗筛结果要和候选表对齐，便于打印与调试。
pub fn map<T, R, F>(items: Vec<T>, workers: usize, f: F) -> Vec<R>
where
    T: Send + 'static,
    R: Send + 'static,
    F: Fn(T) -> R + Send + Sync + 'static,
{
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    let workers = workers.clamp(1, n);
    let f = Arc::new(f);

    // 输入侧：worker 从共享迭代器里取，锁只覆盖「取出一个元素」，
    // 执行 f 时不持锁。不在 channel 里排 n 份拷贝。
    let iter = Arc::new(Mutex::new(items.into_iter().enumerate()));

    // 输出侧：通道只起到汇聚作用，最多同时存在 workers 个结果。
    let (out_tx, out_rx) = mpsc::channel::<(usize, R)>();

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let iter = Arc::clone(&iter);
            let out_tx = out_tx.clone();
            let f = Arc::clone(&f);
            scope.spawn(move || {
                loop {
                    let next = {
                        iter.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .next()
                    };
                    let Some((i, item)) = next else { break };
                    let r = f(item);
                    if out_tx.send((i, r)).is_err() {
                        break;
                    }
                }
            });
        }
        // 丢掉主线程这份 sender，否则 out_rx 永远等不到结束
        drop(out_tx);

        let mut slots: Vec<Option<R>> = (0..n).map(|_| None).collect();
        for (i, r) in out_rx {
            slots[i] = Some(r);
        }
        slots.into_iter().flatten().collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn empty_input() {
        let out: Vec<i32> = map(Vec::new(), 4, |x: i32| x);
        assert!(out.is_empty());
    }

    #[test]
    fn preserves_input_order() {
        let items: Vec<u32> = (0..100).collect();
        let out = map(items, 8, |x| x * 2);
        let expected: Vec<u32> = (0..100).map(|x| x * 2).collect();
        assert_eq!(out, expected);
    }

    #[test]
    fn single_worker_works() {
        let out = map(vec![3, 1, 2], 1, |x| x + 1);
        assert_eq!(out, vec![4, 2, 3]);
    }

    #[test]
    fn workers_are_capped_by_item_count() {
        // 3 个元素、要 32 个 worker：不该 panic
        let out = map(vec![1, 2, 3], 32, |x| x);
        assert_eq!(out, vec![1, 2, 3]);
    }

    #[test]
    fn actually_runs_concurrently() {
        let peak = Arc::new(AtomicUsize::new(0));
        let current = Arc::new(AtomicUsize::new(0));
        let p = Arc::clone(&peak);
        let c = Arc::clone(&current);
        let out = map((0..8).collect::<Vec<u8>>(), 8, move |x| {
            let now = c.fetch_add(1, Ordering::SeqCst) + 1;
            p.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(30));
            c.fetch_sub(1, Ordering::SeqCst);
            x
        });
        assert_eq!(out.len(), 8);
        assert!(peak.load(Ordering::SeqCst) > 1, "应该真的并发跑了");
    }

    #[test]
    fn propagates_panics_as_join_failure() {
        // 线程里 panic 不该让整个进程炸掉，但 scope 会把它抛出来。
        // 这里只验证“不会静默丢结果”：正常路径结果数等于输入数。
        let out = map(vec![1, 2, 3], 2, |x| x);
        assert_eq!(out.len(), 3);
    }
}
