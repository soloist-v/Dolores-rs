use std::future::poll_fn;
use std::task::{Context, Poll, Waker};
use std::{
    cell::UnsafeCell,
    ops::{Deref, DerefMut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle = 0,
    Writing = 1,
    Ready = 2,
    Reading = 3,
}

impl State {
    #[inline(always)]
    const fn as_u8(self) -> u8 {
        self as u8
    }
}

struct Value<T> {
    state: AtomicU8,
    closed: AtomicBool,
    data: UnsafeCell<Option<T>>,
}

unsafe impl<T: Send> Send for Value<T> {}
unsafe impl<T: Send> Sync for Value<T> {}

pub struct MailboxWriter<T> {
    value: Arc<Value<T>>,
    reader_waker: Arc<parking_lot::Mutex<Option<Waker>>>,
    writer_waker: Arc<parking_lot::Mutex<Option<Waker>>>,
}

impl<T> Clone for MailboxWriter<T> {
    fn clone(&self) -> Self {
        Self {
            reader_waker: self.reader_waker.clone(),
            writer_waker: self.writer_waker.clone(),
            value: Arc::clone(&self.value),
        }
    }
}

pub struct MailboxReader<T> {
    value: Arc<Value<T>>,
    reader_waker: Arc<parking_lot::Mutex<Option<Waker>>>,
    writer_waker: Arc<parking_lot::Mutex<Option<Waker>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecvError;

impl std::fmt::Display for RecvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("mailbox closed")
    }
}

impl std::error::Error for RecvError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendError<T>(pub T);

impl<T> std::fmt::Display for SendError<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("mailbox closed")
    }
}

impl<T: std::fmt::Debug> std::error::Error for SendError<T> {}

pub struct ValueGuard<'a, T> {
    state: &'a AtomicU8,
    writer_waker: &'a parking_lot::Mutex<Option<Waker>>,
    value: Option<T>,
}

impl<T> Deref for ValueGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value.as_ref().unwrap()
    }
}

impl<T> DerefMut for ValueGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.value.as_mut().unwrap()
    }
}

impl<T> ValueGuard<'_, T> {
    #[inline]
    pub fn take_inner(&mut self) -> T {
        self.value.take().unwrap()
    }
}

impl<T> Drop for ValueGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        let old = self.state.swap(State::Idle.as_u8(), Ordering::Release);

        debug_assert_eq!(old, State::Reading.as_u8());
        wake_waiter(self.writer_waker);
    }
}

impl<T> MailboxWriter<T> {
    #[inline]
    pub fn try_send(&self, value: T) -> Result<(), T> {
        if self.value.closed.load(Ordering::Acquire) {
            return Err(value);
        }

        if self
            .value
            .state
            .compare_exchange(
                State::Idle.as_u8(),
                State::Writing.as_u8(),
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .is_err()
        {
            return Err(value);
        }

        if self.value.closed.load(Ordering::Acquire) {
            self.value
                .state
                .store(State::Idle.as_u8(), Ordering::Release);
            wake_waiter(&self.reader_waker);
            wake_waiter(&self.writer_waker);
            return Err(value);
        }

        // SAFETY:
        //
        // 成功进入 Writing 后，Writer 独占 data。
        // Reader 只能从 Ready 状态读取，因此不会发生并发访问。
        unsafe {
            *self.value.data.get() = Some(value);
        }

        // Release 发布数据
        self.value
            .state
            .store(State::Ready.as_u8(), Ordering::Release);
        wake_waiter(&self.reader_waker);
        Ok(())
    }

    pub async fn send(&self, value: T) -> Result<(), SendError<T>> {
        let mut value = Some(value);
        poll_fn(|cx| self.poll_send(cx, &mut value)).await
    }

    pub fn close(&self) {
        if !self.value.closed.swap(true, Ordering::AcqRel) {
            wake_waiter(&self.reader_waker);
            wake_waiter(&self.writer_waker);
        }
    }

    pub fn is_closed(&self) -> bool {
        self.value.closed.load(Ordering::Acquire)
    }

    fn poll_send(
        &self,
        cx: &mut Context<'_>,
        value: &mut Option<T>,
    ) -> Poll<Result<(), SendError<T>>> {
        let next = value
            .take()
            .expect("mailbox send future polled after completion");
        match self.try_send(next) {
            Ok(()) => Poll::Ready(Ok(())),
            Err(next) if self.is_closed() => Poll::Ready(Err(SendError(next))),
            Err(next) => {
                register_waker(&self.writer_waker, cx.waker());

                match self.try_send(next) {
                    Ok(()) => {
                        clear_matching_waker(&self.writer_waker, cx.waker());
                        Poll::Ready(Ok(()))
                    }
                    Err(next) if self.is_closed() => {
                        clear_matching_waker(&self.writer_waker, cx.waker());
                        Poll::Ready(Err(SendError(next)))
                    }
                    Err(next) => {
                        *value = Some(next);
                        Poll::Pending
                    }
                }
            }
        }
    }
}

impl<T> MailboxReader<T> {
    #[inline]
    pub fn try_recv(&self) -> Option<ValueGuard<'_, T>> {
        if self
            .value
            .state
            .compare_exchange(
                State::Ready.as_u8(),
                State::Reading.as_u8(),
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .is_err()
        {
            return None;
        }

        // SAFETY:
        //
        // 成功进入 Reading 后，Reader 独占 data。
        // Writer 必须等待 Guard Drop 后才能重新进入 Writing。
        let value = unsafe { (&mut *self.value.data.get()).take() };

        debug_assert!(value.is_some());

        Some(ValueGuard {
            state: &self.value.state,
            writer_waker: &self.writer_waker,
            value,
        })
    }

    pub async fn recv(&self) -> Result<ValueGuard<'_, T>, RecvError> {
        poll_fn(|cx| self.poll_recv(cx)).await
    }

    pub fn close(&self) {
        if !self.value.closed.swap(true, Ordering::AcqRel) {
            wake_waiter(&self.reader_waker);
            wake_waiter(&self.writer_waker);
        }
    }

    pub fn is_closed(&self) -> bool {
        self.value.closed.load(Ordering::Acquire)
    }

    fn poll_recv(&self, cx: &mut Context<'_>) -> Poll<Result<ValueGuard<'_, T>, RecvError>> {
        if let Some(value) = self.try_recv() {
            return Poll::Ready(Ok(value));
        }

        if self.is_closed_and_drained() {
            return Poll::Ready(Err(RecvError));
        }

        {
            register_waker(&self.reader_waker, cx.waker());
        }

        // Re-check after registering the waker. A writer may publish between
        // the first try_recv and waker registration; without this check, that
        // value could be left ready with no future wakeup.
        if let Some(value) = self.try_recv() {
            clear_matching_waker(&self.reader_waker, cx.waker());
            return Poll::Ready(Ok(value));
        }

        if self.is_closed_and_drained() {
            clear_matching_waker(&self.reader_waker, cx.waker());
            return Poll::Ready(Err(RecvError));
        }

        Poll::Pending
    }

    fn is_closed_and_drained(&self) -> bool {
        self.value.closed.load(Ordering::Acquire)
            && matches!(self.value.state.load(Ordering::Acquire), state if state == State::Idle.as_u8() || state == State::Reading.as_u8())
    }
}

#[inline]
pub fn mailbox<T>() -> (MailboxWriter<T>, MailboxReader<T>) {
    let value = Arc::new(Value {
        state: AtomicU8::new(State::Idle.as_u8()),
        closed: AtomicBool::new(false),
        data: UnsafeCell::new(None),
    });
    let reader_waker = Arc::new(parking_lot::Mutex::new(None));
    let writer_waker = Arc::new(parking_lot::Mutex::new(None));
    (
        MailboxWriter {
            value: value.clone(),
            reader_waker: reader_waker.clone(),
            writer_waker: writer_waker.clone(),
        },
        MailboxReader {
            value,
            reader_waker,
            writer_waker,
        },
    )
}

fn register_waker(slot: &parking_lot::Mutex<Option<Waker>>, waker: &Waker) {
    let mut current = slot.lock();
    if !current
        .as_ref()
        .is_some_and(|current| current.will_wake(waker))
    {
        current.replace(waker.clone());
    }
}

fn clear_matching_waker(slot: &parking_lot::Mutex<Option<Waker>>, waker: &Waker) {
    let mut current = slot.lock();
    if current
        .as_ref()
        .is_some_and(|current| current.will_wake(waker))
    {
        current.take();
    }
}

fn wake_waiter(waker: &parking_lot::Mutex<Option<Waker>>) {
    let mut waker = waker.lock();
    if let Some(waker) = waker.take() {
        waker.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::{RecvError, SendError, mailbox};

    #[tokio::test]
    async fn close_drains_ready_value_then_returns_error() {
        let (tx, rx) = mailbox();

        tx.try_send(1).unwrap();
        assert!(!tx.is_closed());
        assert!(!rx.is_closed());
        tx.close();
        assert!(tx.is_closed());
        assert!(rx.is_closed());

        let mut value = rx.recv().await.expect("ready value should be delivered");
        assert_eq!(value.take_inner(), 1);
        assert!(matches!(rx.recv().await, Err(RecvError)));
        assert_eq!(tx.try_send(2), Err(2));
    }

    #[tokio::test]
    async fn send_waits_until_slot_is_idle() {
        let (tx, rx) = mailbox();
        tx.try_send(1).unwrap();

        let waiting_tx = tx.clone();
        let send_task = tokio::spawn(async move { waiting_tx.send(2).await });

        let value = rx.recv().await.expect("first value should be ready");
        assert_eq!(*value, 1);
        drop(value);

        send_task.await.unwrap().unwrap();
        let mut value = rx.recv().await.expect("second value should be sent");
        assert_eq!(value.take_inner(), 2);
    }

    #[tokio::test]
    async fn send_returns_value_when_closed() {
        let (tx, rx) = mailbox();
        tx.try_send(1).unwrap();

        let waiting_tx = tx.clone();
        let send_task = tokio::spawn(async move { waiting_tx.send(2).await });
        tx.close();

        assert_eq!(send_task.await.unwrap(), Err(SendError(2)));
        let mut value = rx.recv().await.expect("ready value should still drain");
        assert_eq!(value.take_inner(), 1);
        assert!(matches!(rx.recv().await, Err(RecvError)));
    }
}
