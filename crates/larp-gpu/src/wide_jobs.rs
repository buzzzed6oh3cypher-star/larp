//! Bounded FIFO refresh work with one completion object per batch.
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering::{Acquire, AcqRel}};

pub(crate) type Job = Box<dyn FnOnce() + Send>;

pub(crate) struct Completion {
    left: AtomicUsize,
    gate: Mutex<()>,
    done: Condvar,
}
impl Completion {
    pub fn new(n: usize) -> Arc<Self> {
        Arc::new(Self { left: AtomicUsize::new(n), gate: Mutex::new(()), done: Condvar::new() })
    }
    pub fn remaining(&self) -> usize { self.left.load(Acquire) }
    fn finished(&self) {
        // Each worker publishes its writes. The last worker acquires the
        // release sequence; the waiter observes completion with Acquire.
        if self.left.fetch_sub(1, AcqRel) == 1 {
            // Synchronize the transition to sleep, preventing lost wakeups.
            let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
            self.done.notify_all();
        }
    }
    pub fn wait(&self) {
        if self.remaining() == 0 { return; }
        let mut guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        while self.remaining() != 0 {
            guard = self.done.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
    }
}

pub(crate) struct Batch {
    pub id: u64,
    jobs: VecDeque<Job>,
    completion: Arc<Completion>,
}
impl Batch {
    pub fn new(id: u64, jobs: Vec<Job>, completion: Arc<Completion>) -> Self {
        Self { id, jobs: jobs.into(), completion }
    }
}
pub(crate) struct Queued {
    job: Job,
    completion: Arc<Completion>,
}
impl Queued {
    pub fn run(self) {
        (self.job)();
        self.completion.finished();
    }
}
/// Preserve FIFO job dispatch across batches without scanning the queue
/// or allocating a second closure around every job.
pub(crate) fn next(batches: &mut VecDeque<Batch>) -> Option<Queued> {
    while let Some(batch) = batches.front_mut() {
        if let Some(job) = batch.jobs.pop_front() {
            let queued = Queued { job, completion: batch.completion.clone() };
            if batch.jobs.is_empty() { batches.pop_front(); }
            return Some(queued);
        }
        batches.pop_front();
    }
    None
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    #[test]
    fn fifo_and_completion() {
        let out = Arc::new(Mutex::new(Vec::new()));
        let mut q = VecDeque::new();
        let a = Completion::new(3);
        let b = Completion::new(2);
        for (id,start,n,done) in [(1,0,3,&a),(2,3,2,&b)] {
            let jobs = (start..start+n).map(|i| {
                let out = out.clone();
                Box::new(move || out.lock().unwrap().push(i)) as Job
            }).collect();
            q.push_back(Batch::new(id,jobs,done.clone()));
        }
        while let Some(job) = next(&mut q) { job.run(); }
        a.wait(); b.wait();
        assert_eq!(*out.lock().unwrap(), [0,1,2,3,4]);
        assert_eq!(a.remaining(),0);
        assert_eq!(b.remaining(),0);
    }
    #[test]
    fn concurrent_completion() {
        for n in [2,17,64,1024] {
            for _ in 0..16 {
                let counts=Arc::new((0..n).map(|_|AtomicUsize::new(0)).collect::<Vec<_>>());
                let done=Completion::new(n);
                let jobs=(0..n).map(|i| {
                    let counts=counts.clone();
                    Box::new(move || {counts[i].fetch_add(1,Relaxed);}) as Job
                }).collect();
                let q=Mutex::new(VecDeque::from([Batch::new(1,jobs,done.clone())]));
                std::thread::scope(|s| {
                    for _ in 0..4 {
                        let q=&q;
                        s.spawn(move || loop {
                            let job=next(&mut q.lock().unwrap());
                            match job {Some(j)=>j.run(),None=>break}
                        });
                    }
                    done.wait();
                    assert!(counts.iter().all(|v|v.load(Relaxed)==1));
                });
                assert!(q.lock().unwrap().is_empty());
            }
        }
    }
    #[test]
    fn empty_completion() {
        Completion::new(0).wait();
        assert!(next(&mut VecDeque::new()).is_none());
    }
}
