//! Buffers kept per thread between chunks.
//!
//! [`take`] hands out a buffer this thread gave back earlier, or a new one;
//! [`give`] returns it. A buffer is owned by the caller in between and nothing
//! stays borrowed, so a thread pool may run another chunk on the same thread
//! at any point (work stealing): that chunk just finds one buffer fewer.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

/// Off: every buffer is fresh and nothing is kept (for comparisons).
pub static ENABLED: AtomicBool = AtomicBool::new(true);

/// Buffers kept per thread, at most.
const KEEP: usize = 12;
/// Smaller buffers (bytes) are left to the allocator.
const SMALL: usize = 1 << 14;

struct Kept {
  kind: TypeId,
  bytes: usize,
  buf: Box<dyn Any>,
}

thread_local! {
  static FREE: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
}

/// The smallest kept buffer that holds `bytes`, else the largest one.
fn find<T: 'static>(bytes: usize) -> Option<Vec<T>> {
  if bytes < SMALL || !ENABLED.load(Ordering::Relaxed) {
    return None;
  }
  FREE.with_borrow_mut(|free| {
    let kind = TypeId::of::<Vec<T>>();
    let at = free
      .iter()
      .enumerate()
      .filter(|(_, k)| k.kind == kind)
      .min_by_key(|(_, k)| if k.bytes >= bytes { (0, k.bytes) } else { (1, usize::MAX - k.bytes) })?
      .0;
    free.swap_remove(at).buf.downcast::<Vec<T>>().ok().map(|b| *b)
  })
}

/// An empty vector with room for `n` elements.
pub fn take<T: 'static>(n: usize) -> Vec<T> {
  let mut v = find::<T>(n * size_of::<T>()).unwrap_or_default();
  v.clear();
  v.reserve_exact(n);
  v
}

/// Returns a buffer to this thread; the oldest one goes when it holds too many.
pub fn give<T: 'static>(v: Vec<T>) {
  let bytes = v.capacity() * size_of::<T>();
  if bytes < SMALL || !ENABLED.load(Ordering::Relaxed) {
    return;
  }
  // The thread may be shutting down.
  let _ = FREE.try_with(|free| {
    let mut free = free.borrow_mut();
    if free.len() >= KEEP {
      free.remove(0);
    }
    free.push(Kept { kind: TypeId::of::<Vec<T>>(), bytes, buf: Box::new(v) });
  });
}

/// `n` elements of whatever the buffer held before: for buffers that are
/// written before they are read.
pub fn dirty<T: Clone + Default + 'static>(n: usize) -> Vec<T> {
  let Some(mut v) = find::<T>(n * size_of::<T>()) else { return vec![T::default(); n] };
  if v.capacity() < n {
    // Growing would copy the old contents.
    return vec![T::default(); n];
  }
  v.resize(n, T::default());
  v
}

/// `n` zeros.
pub fn zeroed<T: Clone + Default + 'static>(n: usize) -> Vec<T> {
  let mut v = take::<T>(n);
  v.resize(n, T::default());
  v
}

/// Overwrites every kept buffer of `T` with `x` (tests).
pub fn poison<T: Clone + 'static>(x: &T) {
  FREE.with_borrow_mut(|free| {
    for k in free.iter_mut() {
      if let Some(v) = k.buf.downcast_mut::<Vec<T>>() {
        v.fill(x.clone());
      }
    }
  });
}

/// Bytes this thread keeps.
pub fn kept() -> usize {
  FREE.with_borrow(|free| free.iter().map(|k| k.bytes).sum())
}
