//! Optional aggregates for foreground use of apps configured in Nomore.

use crate::stats::{local_date_key, RETENTION_DAYS};
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_SAMPLE_MS: u64 = 10_000;
const MAX_APPS_PER_DAY: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTotals {
    pub observed_ms: u64,
    pub app_ms: u64,
    pub visits: u64,
}

/// Index 0 is without app protection. Index 1 is with app protection.
pub type UsageComparison = [UsageTotals; 2];

pub fn add_comparison(total: &mut UsageComparison, day: UsageComparison) {
    for (total, day) in total.iter_mut().zip(day) {
        total.observed_ms += day.observed_ms;
        total.app_ms += day.app_ms;
        total.visits += day.visits;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UsageDay {
    pub comparison: UsageComparison,
    pub hours: [u32; 24],
    apps: BTreeMap<String, AppTally>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppTally {
    foreground_ms: u64,
    visits: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Sample {
    tick: u64,
    wall_ms: i64,
    protected: bool,
    target: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageSampler(Option<Sample>);

impl UsageSampler {
    /// The caller passes a target only if it is configured in Nomore.
    pub fn record<T: TimeZone>(
        &mut self,
        days: &mut BTreeMap<String, UsageDay>,
        at: DateTime<T>,
        tick: u64,
        eligible: bool,
        protected: bool,
        target: Option<String>,
    ) -> bool {
        self.record_event(days, at, tick, eligible, protected, target, false)
    }

    /// A single app activation marks the end of the prior foreground interval.
    /// A polling observation alone cannot tell when a switch happened.
    #[allow(clippy::too_many_arguments)]
    pub fn record_event<T: TimeZone>(
        &mut self,
        days: &mut BTreeMap<String, UsageDay>,
        at: DateTime<T>,
        tick: u64,
        eligible: bool,
        protected: bool,
        target: Option<String>,
        activation: bool,
    ) -> bool {
        if !eligible {
            self.0 = None;
            return false;
        }
        if self.0.as_ref().is_some_and(|last| tick < last.tick || (tick == last.tick && target == last.target && protected == last.protected)) {
            return false;
        }
        let wall_ms = at.timestamp_millis();
        let same_target = self.0.as_ref().is_some_and(|last| last.target == target);
        let interval = self.0.as_ref().and_then(|last| {
            let elapsed = tick.saturating_sub(last.tick);
            let wall_elapsed = wall_ms - last.wall_ms;
            (elapsed > 0
                && wall_elapsed > 0
                && elapsed <= MAX_SAMPLE_MS
                && elapsed.abs_diff(wall_elapsed.max(0) as u64) <= 1_000)
                .then_some((elapsed, last.protected == protected))
        });
        let visit = target.is_some() && (interval.is_none() || !same_target);
        let elapsed = interval
            .filter(|(_, unchanged)| *unchanged)
            .map_or(0, |(ms, _)| ms);
        if elapsed > 0 {
            let start = at.clone() - Duration::milliseconds(elapsed as i64);
            let last_date = local_date_key(&start);
            let date = local_date_key(&at);
            let continuous_target = if activation {
                self.0.as_ref().and_then(|last| last.target.as_deref())
            } else {
                target.as_deref().filter(|_| same_target)
            };
            if last_date == date {
                days.entry(date)
                    .or_default()
                    .add_time(protected, continuous_target, elapsed);
            } else {
                let since_midnight = u64::from(at.num_seconds_from_midnight()) * 1_000
                    + u64::from(at.timestamp_subsec_millis());
                let today_ms = since_midnight.min(elapsed);
                days.entry(last_date).or_default().add_time(
                    protected,
                    continuous_target,
                    elapsed - today_ms,
                );
                if today_ms > 0 {
                    days.entry(date)
                        .or_default()
                        .add_time(protected, continuous_target, today_ms);
                }
            }
        }
        if let Some(target) = target.as_deref().filter(|_| visit) {
            let day = days.entry(local_date_key(&at)).or_default();
            day.hours[at.hour() as usize] += 1;
            day.comparison[usize::from(protected)].visits += 1;
            if let Some(tally) = day.app(target) {
                tally.visits += 1;
            }
        }
        self.0 = Some(Sample {
            tick,
            wall_ms,
            protected,
            target,
        });
        elapsed > 0 || visit
    }
}

impl UsageDay {
    fn app(&mut self, target: &str) -> Option<&mut AppTally> {
        (self.apps.len() < MAX_APPS_PER_DAY || self.apps.contains_key(target))
            .then(|| self.apps.entry(target.to_owned()).or_default())
    }

    fn add_time(&mut self, protected: bool, target: Option<&str>, elapsed: u64) {
        let total = &mut self.comparison[usize::from(protected)];
        total.observed_ms += elapsed;
        if let Some(target) = target {
            total.app_ms += elapsed;
            if let Some(tally) = self.app(target) {
                tally.foreground_ms += elapsed;
            }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RankedApp {
    target: String,
    #[serde(flatten)]
    tally: AppTally,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DayView {
    date: String,
    #[serde(flatten)]
    day: UsageDayView,
}

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageDayView {
    comparison: UsageComparison,
    hours: [u32; 24],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageView {
    days: Vec<DayView>,
    apps: Vec<RankedApp>,
    comparison: UsageComparison,
}

pub fn view(history: &BTreeMap<String, UsageDay>, today: NaiveDate, range: i64) -> UsageView {
    let range = range.clamp(1, RETENTION_DAYS);
    let mut apps = BTreeMap::<String, AppTally>::new();
    let mut comparison = UsageComparison::default();
    let days = (0..range)
        .rev()
        .map(|offset| {
            let date = today - Duration::days(offset);
            let day = history.get(&date.to_string());
            if let Some(day) = day {
                add_comparison(&mut comparison, day.comparison);
                for (target, observed) in &day.apps {
                    let tally = apps.entry(target.clone()).or_default();
                    tally.visits += observed.visits;
                    tally.foreground_ms += observed.foreground_ms;
                }
            }
            DayView {
                date: date.to_string(),
                day: day
                    .map(|day| UsageDayView {
                        comparison: day.comparison,
                        hours: day.hours,
                    })
                    .unwrap_or_default(),
            }
        })
        .collect();
    let mut apps: Vec<_> = apps
        .into_iter()
        .map(|(target, tally)| RankedApp { target, tally })
        .collect();
    apps.sort_by_key(|app| {
        (
            std::cmp::Reverse(app.tally.visits),
            std::cmp::Reverse(app.tally.foreground_ms),
            app.target.clone(),
        )
    });
    apps.truncate(20);
    UsageView {
        days,
        apps,
        comparison,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn compares_contiguous_observation_without_counting_a_mode_change_as_a_visit() {
        let start = Utc.with_ymd_and_hms(2026, 12, 14, 23, 59, 58).unwrap();
        let mut sampler = UsageSampler::default();
        let mut history = BTreeMap::new();
        let mut sample = |seconds, eligible, protected, app: Option<&str>| {
            sampler.record(
                &mut history,
                start + Duration::seconds(seconds),
                (seconds as u64) * 1_000,
                eligible,
                protected,
                app.map(str::to_owned),
            )
        };

        sample(0, true, false, Some("app:test.chat"));
        sample(4, true, false, Some("app:test.chat"));
        sample(5, true, true, Some("app:test.chat"));
        sample(7, true, true, Some("app:test.chat"));
        sample(9, true, true, None);
        sample(10, false, true, None);
        sample(40, true, true, None);
        sample(54, true, true, None);

        let yesterday = &history["2026-12-14"];
        let today = &history["2026-12-15"];
        assert_eq!(yesterday.hours[23], 1);
        assert_eq!(yesterday.comparison[0].observed_ms, 2_000);
        assert_eq!(today.comparison[0].app_ms, 2_000);
        assert_eq!(today.comparison[1].observed_ms, 4_000);
        assert_eq!(today.comparison[1].app_ms, 2_000);
        assert_eq!(today.comparison[1].visits, 0);
        let view = view(&history, start.date_naive() + Duration::days(1), 7);
        assert_eq!(view.apps[0].tally.visits, 1);
        assert_eq!(view.apps[0].tally.foreground_ms, 6_000);
    }
}

#[cfg(test)]
mod activation_tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn exact_switch_charges_the_departing_app_and_skips_ambiguous_time() {
        let at = Utc.with_ymd_and_hms(2026, 12, 14, 23, 59, 59).unwrap();
        let mut sampler = UsageSampler::default();
        let mut history = BTreeMap::new();
        for (ms, app, event, protected) in [
            (0, "a", false, false), (1500, "b", true, false), (1500, "b", true, false),
            (2000, "c", false, false), (3000, "b", true, true), (18000, "a", true, true),
        ] {
            sampler.record_event(&mut history, at + Duration::milliseconds(ms), ms as u64,
                true, protected, Some(app.to_owned()), event);
        }
        assert_eq!(history["2026-12-14"].apps["a"].foreground_ms, 1000);
        let day = &history["2026-12-15"];
        assert_eq!(day.apps["a"].foreground_ms, 500);
        assert_eq!(day.apps["b"].foreground_ms, 0);
        assert_eq!(day.apps["b"].visits, 2);
        assert_eq!(day.comparison[1].observed_ms, 0);
    }
}
