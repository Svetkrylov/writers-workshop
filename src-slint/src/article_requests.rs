use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;

use serde_json::Value;

use crate::settings::Result;

type SerialCallback<'a> = &'a mut dyn FnMut(&str, Value) -> Result<Value>;

type RemoteCallback<'a> = &'a (dyn Fn(&str, Value) -> Result<Value> + Sync);

const MAX_WORKERS: usize = 4;

pub(crate) enum ArticleRequests<'a> {
    /// Sequential execution with a mutable callback.
    Serial(SerialCallback<'a>),
    /// Concurrent execution with an immutable, `Sync` callback.
    Remote(RemoteCallback<'a>),
}

impl<'a> ArticleRequests<'a> {
    /// Invoke the underlying callback for a single request.
    pub(crate) fn call(&mut self, prompt: &str, data: Value) -> Result<Value> {
        match self {
            ArticleRequests::Serial(cb) => cb(prompt, data),
            ArticleRequests::Remote(cb) => (*cb)(prompt, data),
        }
    }

    /// Apply `work` to every input, preserving input order in the result.
    ///
    /// * `Serial` runs `work` sequentially on the caller thread.
    /// * `Remote` runs at most `min(4, input.len())` workers, scheduling the
    ///   next index dynamically as each finishes. Results are stored by index
    ///   and returned in input order.
    /// * On the first error, scheduling stops and the failure is propagated;
    ///   in-flight tasks are allowed to finish (matching scoped-thread
    ///   semantics), but no partial success vector is returned.
    pub(crate) fn map<T, U>(
        &mut self,
        input: &[T],
        work: impl Fn(&T, &mut dyn FnMut(&str, Value) -> Result<Value>) -> Result<U> + Sync,
    ) -> Result<Vec<U>>
    where
        T: Sync,
        U: Send,
    {
        match self {
            ArticleRequests::Serial(cb) => {
                let mut out = Vec::with_capacity(input.len());
                for item in input {
                    out.push(work(item, *cb)?);
                }
                Ok(out)
            }
            ArticleRequests::Remote(cb) => {
                let n = input.len();
                if n == 0 {
                    return Ok(Vec::new());
                }
                if n == 1 {
                    // Single-item fast path: no worker threads needed, but still
                    // go through the callback contract.
                    let mut f = |p: &str, v: Value| (*cb)(p, v);
                    let out = work(&input[0], &mut f)?;
                    return Ok(vec![out]);
                }

                let workers = n.min(MAX_WORKERS);
                let next = AtomicUsize::new(0);
                let stop = AtomicBool::new(false);

                // Results are written exactly once per index by exactly one
                // worker. The Mutex only guards the slot and is never held while
                // `work` (or the user callback) is running.
                let results: Vec<Mutex<Option<std::result::Result<U, String>>>> =
                    (0..n).map(|_| Mutex::new(None)).collect();

                let work = &work;
                let cb_ref: &RemoteCallback<'_> = cb;

                thread::scope(|scope| {
                    for _ in 0..workers {
                        let next = &next;
                        let stop = &stop;
                        let results = &results;
                        let input = input;
                        scope.spawn(move || {
                            loop {
                                if stop.load(Ordering::Acquire) {
                                    return;
                                }
                                let idx = next.fetch_add(1, Ordering::AcqRel);
                                if idx >= n {
                                    return;
                                }

                                // Convert the upstream boxed error to a plain
                                // String on the worker thread, then rebuild the
                                // boxed error on the caller thread.
                                let mut f = |p: &str, v: Value| (*cb_ref)(p, v);
                                let res = work(&input[idx], &mut f);
                                match res {
                                    Ok(value) => {
                                        let mut slot = results[idx]
                                            .lock()
                                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                                        *slot = Some(Ok(value));
                                    }
                                    Err(err) => {
                                        let msg = err.to_string();
                                        let mut slot = results[idx]
                                            .lock()
                                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                                        *slot = Some(Err(msg));
                                        stop.store(true, Ordering::Release);
                                        return;
                                    }
                                }
                            }
                        });
                    }
                });

                // Reassemble in input order and surface the first failure in
                // index order (deterministic).
                let mut out = Vec::with_capacity(n);
                let mut first_err: Option<String> = None;
                for (idx, slot) in results.into_iter().enumerate() {
                    let value = slot.into_inner().unwrap_or_else(|p| p.into_inner());
                    match value {
                        Some(Ok(v)) => {
                            if first_err.is_none() {
                                out.push(v);
                            }
                        }
                        Some(Err(msg)) => {
                            if first_err.is_none() {
                                first_err = Some(msg);
                            }
                        }
                        None => {
                            // Slot was never filled because stop was set before
                            // the worker reached it.
                            if first_err.is_none() {
                                first_err = Some(format!(
                                    "article request worker stopped before index {idx}"
                                ));
                            }
                        }
                    }
                }

                match first_err {
                    Some(msg) => Err(msg.into()),
                    None => Ok(out),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    fn ok_value(s: &str) -> Result<Value> {
        Ok(Value::from(s))
    }

    #[test]
    fn serial_runs_in_order_and_short_circuits() {
        let mut cb =
            |prompt: &str, data: Value| ok_value(&format!("{prompt}:{}", data.as_str().unwrap()));
        let mut req = ArticleRequests::Serial(&mut cb);
        let input = vec!["a", "b", "c"];

        let out = req
            .map(&input, |item, call| call(*item, Value::from("x")))
            .expect("serial map should succeed");

        assert_eq!(
            out,
            vec![Value::from("a:x"), Value::from("b:x"), Value::from("c:x")]
        );

        let calls = AtomicUsize::new(0);
        let mut err_cb = |_prompt: &str, _data: Value| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            if n == 1 {
                Err("boom".into())
            } else {
                ok_value("ok")
            }
        };
        let mut err_req = ArticleRequests::Serial(&mut err_cb);
        let err = err_req.map(&input, |item, call| call(item, Value::from("x")));
        assert!(err.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn remote_zero_and_one_inputs() {
        let cb = |_prompt: &str, data: Value| ok_value(data.as_str().unwrap());
        let mut req = ArticleRequests::Remote(&cb);

        let empty: Vec<Value> = Vec::new();
        let out: Vec<Value> = req
            .map(&empty, |_item, _call| {
                panic!("must not run for empty input")
            })
            .expect("empty should succeed");
        assert!(out.is_empty());

        let out = req
            .map(&["one"], |item, call| call(item, Value::from(*item)))
            .expect("single input should succeed");
        assert_eq!(out, vec![Value::from("one")]);
    }

    #[test]
    fn remote_bounds_concurrency_and_keeps_order() {
        let active = AtomicUsize::new(0);
        let max_active = AtomicUsize::new(0);

        let cb = |_prompt: &str, data: Value| ok_value(data.as_str().unwrap());
        let mut req = ArticleRequests::Remote(&cb);

        let input: Vec<usize> = (0..20).collect();
        let out = req
            .map(&input, |item, call| {
                let cur = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(cur, Ordering::SeqCst);

                let delay = match *item {
                    0 => Duration::from_millis(80),
                    1 => Duration::from_millis(60),
                    2 => Duration::from_millis(40),
                    _ => Duration::from_millis(2),
                };
                thread::sleep(delay);

                let res = call("p", Value::from(item.to_string()));
                active.fetch_sub(1, Ordering::SeqCst);
                res.map(|v| v.as_str().unwrap().parse::<usize>().expect("numeric value"))
            })
            .expect("remote map should succeed");

        assert_eq!(out, input, "results must be in original input order");
        assert_eq!(out.len(), input.len(), "no input may be dropped");
        assert!(
            max_active.load(Ordering::SeqCst) <= 4,
            "concurrency must be bounded by 4"
        );
        assert!(
            max_active.load(Ordering::SeqCst) >= 2,
            "test should actually observe concurrency"
        );
    }

    #[test]
    fn remote_stops_on_first_error_and_propagates() {
        let calls = Arc::new(AtomicUsize::new(0));
        let cb = {
            let calls = Arc::clone(&calls);
            move |_prompt: &str, data: Value| -> Result<Value> {
                let n = calls.fetch_add(1, Ordering::SeqCst);
                if n == 3 {
                    Err("worker failure".into())
                } else {
                    thread::sleep(Duration::from_millis(20));
                    ok_value(data.as_str().unwrap())
                }
            }
        };
        let mut req = ArticleRequests::Remote(&cb);
        let input: Vec<usize> = (0..50).collect();

        let err = req
            .map(&input, |item, call| {
                call("p", Value::from(item.to_string()))
            })
            .expect_err("remote map must propagate failure");

        let msg = err.to_string();
        assert!(
            msg.contains("worker failure"),
            "unexpected error message: {msg}"
        );
        assert!(
            calls.load(Ordering::SeqCst) < input.len(),
            "scheduling must stop on first error"
        );
    }
}
