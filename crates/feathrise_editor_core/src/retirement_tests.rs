//! 共用后台析构调度的隔离验证；tracker 和长寿命门只属于测试夹具。

use super::{AuthoringRetirement, poll};
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, TaskPool}};
use std::{
    sync::{Arc, Condvar, Mutex, Weak, mpsc},
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

#[derive(Debug)]
enum DropEvent {
    Started(ThreadId),
    Finished { thread: ThreadId, timed_out: bool },
}

#[derive(Default)]
struct Latch {
    released: Mutex<bool>,
    wake: Condvar,
}

impl Latch {
    fn release(&self) {
        *self.released.lock().expect("测试释放锁不能中毒") = true;
        self.wake.notify_all();
    }
}

// 断言失败时也唤醒后台，避免测试把共享任务池永久占住。
struct ReleaseOnDrop(Arc<Latch>);
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) { self.0.release(); }
}

struct BlockedDrop {
    latch: Arc<Latch>,
    events: mpsc::Sender<DropEvent>,
    requester: ThreadId,
}
impl Drop for BlockedDrop {
    fn drop(&mut self) {
        let thread = thread::current().id();
        let _ = self.events.send(DropEvent::Started(thread));
        if thread == self.requester {
            let _ = self.events.send(DropEvent::Finished { thread, timed_out: true });
            return; // 非多线程配置应直接失败，不能阻塞执行测试的帧线程。
        }
        let released = self.latch.released.lock().expect("测试释放锁不能中毒");
        let (released, timeout) = self.latch.wake.wait_timeout_while(
            released, Duration::from_secs(10), |released| !*released,
        ).expect("测试等待锁不能中毒");
        drop(released);
        let _ = self.events.send(DropEvent::Finished { thread, timed_out: timeout.timed_out() });
    }
}

fn blocked_drop() -> (BlockedDrop, mpsc::Receiver<DropEvent>, ReleaseOnDrop) {
    let latch = Arc::new(Latch::default());
    let (events, receiver) = mpsc::channel();
    (BlockedDrop { latch: Arc::clone(&latch), events, requester: thread::current().id() },
        receiver, ReleaseOnDrop(latch))
}

// 完成凭据位于负载后，与待接线方案的析构顺序一致；这不是 bevy_asset 的内部类型。
struct Retired<T: Send + Sync + 'static> {
    _value: T,
    _completion: Arc<()>,
}

fn app() -> App {
    AsyncComputeTaskPool::get_or_init(TaskPool::new);
    let mut app = App::new();
    app.init_resource::<AuthoringRetirement>().add_systems(Update, poll);
    app
}

fn finish_retirement(app: &mut App, tickets: &[Weak<()>]) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.update();
        let retirement = app.world().resource::<AuthoringRetirement>();
        if tickets.iter().all(|ticket| ticket.strong_count() == 0)
            && retirement.pending.is_empty() && retirement.task.is_none() { return; }
        assert!(Instant::now() < deadline, "真实后台退休未在测试期限内完成");
        thread::yield_now();
    }
}

#[test]
fn authoring_retirement_poll_releases_ticket_only_after_worker_drop() {
    let mut app = app();
    let (payload, events, release) = blocked_drop();
    let completion = Arc::new(());
    let ticket = Arc::downgrade(&completion);
    app.world_mut().resource_mut::<AuthoringRetirement>().push(Retired {
        _value: payload, _completion: completion,
    });
    assert_eq!(app.world().resource::<AuthoringRetirement>().pending.len(), 1);
    assert!(ticket.upgrade().is_some(), "仅排队不能算后台完成");

    app.update(); // 调用生产 poll，任务在实际 Bevy 异步池执行。
    let worker = match events.recv_timeout(Duration::from_secs(5)).expect("后台析构未启动") {
        DropEvent::Started(thread) => thread,
        event => panic!("收到意外顺序的析构事件：{event:?}"),
    };
    assert_ne!(worker, thread::current().id());
    app.update();
    let retirement = app.world().resource::<AuthoringRetirement>();
    assert!(retirement.pending.is_empty());
    assert!(retirement.task.is_some());
    assert!(ticket.upgrade().is_some(), "后台仍持有负载时凭据必须存活");

    release.0.release();
    match events.recv_timeout(Duration::from_secs(5)).expect("后台析构未结束") {
        DropEvent::Finished { thread, timed_out } => {
            assert_eq!(thread, worker);
            assert!(!timed_out, "必须由测试实际唤醒后台");
        }
        event => panic!("收到意外顺序的析构事件：{event:?}"),
    }
    finish_retirement(&mut app, &[ticket]);
}

struct FixtureTracker {
    identity: Arc<()>,
    _payload: Option<BlockedDrop>,
}
impl FixtureTracker {
    fn new(payload: Option<BlockedDrop>) -> Self {
        Self { identity: Arc::new(()), _payload: payload }
    }
}

// 仅用于证实所有权方案与真实 poll 的配合；正式代码尚无此接口或接线。
struct FixtureOwner {
    current: FixtureTracker,
    in_flight: Option<Weak<()>>,
    requested: bool,
}
impl FixtureOwner {
    fn new(payload: Option<BlockedDrop>) -> Self {
        Self { current: FixtureTracker::new(payload), in_flight: None, requested: false }
    }

    fn request(&mut self, retirement: &mut AuthoringRetirement) -> bool {
        self.requested = true;
        self.advance(retirement)
    }

    fn advance(&mut self, retirement: &mut AuthoringRetirement) -> bool {
        if !self.requested || self.in_flight.as_ref().is_some_and(|ticket| ticket.strong_count() != 0) {
            return false;
        }
        let old = std::mem::replace(&mut self.current, FixtureTracker::new(None));
        let completion = Arc::new(());
        self.in_flight = Some(Arc::downgrade(&completion));
        retirement.push(Retired { _value: old, _completion: completion });
        self.requested = false;
        true
    }

    fn cancel(&mut self) { self.requested = false; }
}

#[test]
fn authoring_retirement_rebuild_slot_survives_replacement_and_cancel() {
    let mut app = app();
    let (payload, events, release) = blocked_drop();
    let mut first = FixtureOwner::new(Some(payload));
    let mut other = FixtureOwner::new(None);
    let original = Arc::clone(&first.current.identity);
    {
        let mut retirement = app.world_mut().resource_mut::<AuthoringRetirement>();
        assert!(first.request(&mut retirement));
        assert!(!Arc::ptr_eq(&original, &first.current.identity));
        assert!(!first.request(&mut retirement), "排队但未析构时不可再次替换");
        first.cancel();
        assert!(!first.advance(&mut retirement), "取消等待后不能继续重建");
    }
    let current = Arc::clone(&first.current.identity);
    let first_ticket = first.in_flight.as_ref().unwrap().clone();
    app.update();
    let worker = match events.recv_timeout(Duration::from_secs(5)).expect("后台析构未启动") {
        DropEvent::Started(thread) => thread,
        event => panic!("收到意外顺序的析构事件：{event:?}"),
    };
    assert_ne!(worker, thread::current().id());
    {
        let mut retirement = app.world_mut().resource_mut::<AuthoringRetirement>();
        assert!(!first.request(&mut retirement), "后台析构期间仍须背压");
        assert!(Arc::ptr_eq(&current, &first.current.identity));
        assert!(other.request(&mut retirement), "独立证明槽不应被无关组阻止");
        first.cancel();
    }
    let other_ticket = other.in_flight.as_ref().unwrap().clone();
    app.update();
    assert_eq!(app.world().resource::<AuthoringRetirement>().pending.len(), 1,
        "第二份交接应由同一真实退休器排队");
    assert!(first_ticket.upgrade().is_some());
    assert!(other_ticket.upgrade().is_some());

    release.0.release();
    match events.recv_timeout(Duration::from_secs(5)).expect("后台析构未结束") {
        DropEvent::Finished { thread, timed_out } => { assert_eq!(thread, worker); assert!(!timed_out); }
        event => panic!("收到意外顺序的析构事件：{event:?}"),
    }
    finish_retirement(&mut app, &[first_ticket, other_ticket]);
    {
        let mut retirement = app.world_mut().resource_mut::<AuthoringRetirement>();
        assert!(!first.advance(&mut retirement), "取消的旧请求不能在完成后自动复活");
        assert!(Arc::ptr_eq(&current, &first.current.identity));
        assert!(first.request(&mut retirement), "前次实际析构后允许新的受控换代");
        assert!(!Arc::ptr_eq(&current, &first.current.identity));
        assert!(!first.request(&mut retirement), "第二次交接入队后继续保持单槽");
        first.cancel();
    }
    finish_retirement(&mut app, &[first.in_flight.as_ref().unwrap().clone()]);
}
