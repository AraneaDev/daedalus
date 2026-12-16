use std::time::{Duration, Instant};

pub struct Pending<K>(Vec<(K, Instant)>);

impl<K: Eq + Clone> Pending<K> {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn schedule(&mut self, key: K, now: Instant, delay: Duration) {
        if !self.0.iter().any(|(queued, _)| queued == &key) {
            self.0.push((key, now + delay));
        }
    }

    pub fn poll(&mut self, now: Instant, live: impl Fn(&K) -> bool) -> (Vec<K>, Option<Instant>) {
        let mut due = Vec::new();
        let mut next = None;
        self.0.retain(|(key, at)| {
            if !live(key) {
                return false;
            }
            if *at <= now {
                due.push(key.clone());
                return false;
            }
            next = Some(next.map_or(*at, |old: Instant| old.min(*at)));
            true
        });
        (due, next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acknowledgement_removes_pending_alert_before_deadline() {
        let start = Instant::now();
        let mut pending = Pending::new();
        pending.schedule(1, start, Duration::from_secs(5));
        assert_eq!(pending.poll(start, |_| false), (vec![], None));
        assert_eq!(
            pending.poll(start + Duration::from_secs(6), |_| true),
            (vec![], None)
        );
    }

    #[test]
    fn duplicate_observation_does_not_restart_timer_or_repeat_delivery() {
        let start = Instant::now();
        let delay = Duration::from_secs(5);
        let mut pending = Pending::new();
        pending.schedule(1, start, delay);
        pending.schedule(1, start + Duration::from_secs(1), delay);
        pending.schedule(2, start, Duration::ZERO);
        assert_eq!(
            pending.poll(start, |_| true),
            (vec![2], Some(start + delay))
        );
        assert_eq!(pending.poll(start + delay, |_| true), (vec![1], None));
        assert_eq!(
            pending.poll(start + delay + delay, |_| true),
            (vec![], None)
        );
    }
}
