use super::{Generation, Outcome, Rates, Store, Tokens, median, median_sorted};
use crate::agent::subagents::Child;
use anyhow::Result;
use chrono::{Days, Local, NaiveDate, TimeZone, Timelike};
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, HashMap};
use std::ops::RangeInclusive;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Agents {
    #[default]
    All,
    Main,
    Subagents,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Filter {
    pub dates: RangeInclusive<NaiveDate>,
    pub limit_account: Option<String>,
    pub project: Option<PathBuf>,
    pub model: Option<String>,
    pub agents: Agents,
}

impl Filter {
    pub fn new(dates: RangeInclusive<NaiveDate>) -> Self {
        Self {
            dates,
            limit_account: None,
            project: None,
            model: None,
            agents: Agents::All,
        }
    }

    fn includes(&self, session: Option<&ActivitySession>) -> bool {
        let Some(session) = session else {
            return self.project.is_none() && self.agents == Agents::All;
        };
        self.project.as_ref().is_none_or(|p| *p == session.project)
            && match self.agents {
                Agents::All => true,
                Agents::Main => session.child.is_none(),
                Agents::Subagents => session.child.is_some(),
            }
    }
}

#[derive(Debug)]
pub struct ActivitySession {
    pub project: PathBuf,
    pub child: Option<Child>,
    pub title: Option<String>,
    pub totals: Totals,
}

#[derive(Debug, Default)]
pub struct Totals {
    pub prompts: u64,
    pub steering: u64,
    pub answers: u64,
    pub characters: u64,
    pub attachments: u64,
    pub turns: u64,
    pub working_time: Duration,
    pub tools: u64,
    pub responses: u64,
    pub tokens: Tokens,
    pub compactions: Tokens,
}

#[derive(Debug, Default)]
pub struct CalendarDay {
    pub totals: Totals,
    pub subagents: Totals,
    pub unattributed: Totals,
    pub hourly_prompts: [u64; 24],
    pub sessions: BTreeMap<String, SessionDay>,
}

#[derive(Debug)]
pub struct SessionDay {
    pub first_ms: i64,
    pub totals: Totals,
}

#[derive(Debug, Default)]
pub struct Report {
    pub limits: super::LimitHistory,
    pub totals: Totals,
    pub hourly_prompts: [u64; 24],
    pub previous: Totals,
    pub subagents: Totals,
    pub unattributed: Totals,
    pub projects: BTreeMap<PathBuf, Totals>,
    pub models: BTreeMap<String, Totals>,
    pub sessions: BTreeMap<String, ActivitySession>,
    pub calendar: BTreeMap<NaiveDate, CalendarDay>,
    pub generation: Vec<Generation>,
    pub performance: Performance,
}

#[derive(Debug)]
pub struct Turn {
    pub id: String,
    pub session: String,
    pub anchor: Option<String>,
    pub started_ms: i64,
    pub duration: Option<Duration>,
    pub outcome: Outcome,
    pub model: String,
    pub effort: String,
    pub fast: bool,
}

#[derive(Debug, Default)]
pub struct ToolStats {
    pub calls: u64,
    pub failed: u64,
    pub stopped: u64,
    pub interrupted: u64,
    pub median: Option<Duration>,
    pub total_time: Duration,
}

pub const TURN_BUCKETS_SECONDS: [u64; 5] = [30, 60, 120, 300, 600];

#[derive(Debug, Default)]
pub struct Performance {
    pub turns: Vec<Turn>,
    pub median: Option<Duration>,
    pub p90: Option<Duration>,
    pub histogram: [u64; TURN_BUCKETS_SECONDS.len() + 1],
    pub tools: BTreeMap<String, ToolStats>,
}

#[derive(Debug)]
pub struct Span {
    pub started_ms: i64,
    pub duration: Option<Duration>,
    pub kind: SpanKind,
}

#[derive(Debug)]
pub enum SpanKind {
    Response {
        model: String,
        effort: String,
        fast: bool,
        compaction: bool,
        tokens: Tokens,
    },
    Tool {
        call: String,
        name: String,
        parent: Option<String>,
        outcome: Outcome,
    },
    Subagent {
        session: String,
        outcome: Outcome,
    },
}

fn elapsed(started: i64, finished: Option<i64>) -> Option<Duration> {
    finished.map(|end| Duration::from_millis((end - started).max(0) as u64))
}

fn day_start(date: NaiveDate) -> i64 {
    let mut time = date.and_time(chrono::NaiveTime::MIN);
    loop {
        if let Some(first) = Local.from_local_datetime(&time).earliest() {
            return first.timestamp_millis();
        }
        time += chrono::Duration::minutes(1);
    }
}

struct Reader<'a> {
    db: &'a Connection,
    filter: &'a Filter,
    previous: NaiveDate,
    sessions: HashMap<String, ActivitySession>,
    report: Report,
}

impl Reader<'_> {
    fn session(&mut self, id: &str) -> Result<()> {
        if self.sessions.contains_key(id) {
            return Ok(());
        }
        let mut query = self.db.prepare_cached(
            "SELECT a.project, a.child, json_extract(s.summary,'$.title')
             FROM activity_session a LEFT JOIN sessions s ON s.id=a.id WHERE a.id=?1",
        )?;
        let (project, child, title) = query.query_row([id], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get(2)?,
            ))
        })?;
        self.sessions.insert(
            id.to_owned(),
            ActivitySession {
                project: std::ffi::OsString::from_vec(project).into(),
                child: child.as_deref().map(serde_json::from_str).transpose()?,
                title,
                totals: Totals::default(),
            },
        );
        Ok(())
    }

    fn add(&mut self, row: &rusqlite::Row, at: i64, count: impl Fn(&mut Totals)) -> Result<bool> {
        let time = Local.timestamp_millis_opt(at).unwrap();
        let date = time.date_naive();
        if date < self.previous || date > *self.filter.dates.end() {
            return Ok(false);
        }
        let sid = row.get::<_, Option<String>>("session")?;
        if let Some(id) = &sid {
            self.session(id)?;
        }
        let session = sid
            .as_ref()
            .map(|id| self.sessions.get_mut(id).expect("loaded session"));
        if !self.filter.includes(session.as_deref()) {
            return Ok(false);
        }
        let report = &mut self.report;
        if date < *self.filter.dates.start() {
            count(&mut report.previous);
            return Ok(false);
        }
        let day = report.calendar.entry(date).or_default();
        let before = day.totals.prompts;
        count(&mut day.totals);
        let prompts = day.totals.prompts - before;
        day.hourly_prompts[time.hour() as usize] += prompts;
        report.hourly_prompts[time.hour() as usize] += prompts;
        count(&mut report.totals);
        count(report.models.entry(row.get("model")?).or_default());
        if let (Some(id), Some(session)) = (sid, session) {
            count(&mut session.totals);
            count(report.projects.entry(session.project.clone()).or_default());
            if session.child.is_some() {
                count(&mut report.subagents);
                count(&mut day.subagents);
            }
            let entry = day.sessions.entry(id).or_insert_with(|| SessionDay {
                first_ms: at,
                totals: Totals::default(),
            });
            entry.first_ms = entry.first_ms.min(at);
            count(&mut entry.totals);
        } else {
            count(&mut report.unattributed);
            count(&mut day.unattributed);
        }
        Ok(true)
    }

    fn prompts(&mut self, bounds: &[&dyn rusqlite::ToSql]) -> Result<()> {
        let mut stmt = self.db.prepare(
            "SELECT sent, session, model, kind, characters, attachments FROM activity_prompt
            WHERE sent >= ?1 AND sent < ?2 AND (?3 IS NULL OR model=?3)",
        )?;
        let mut rows = stmt.query(bounds)?;
        while let Some(row) = rows.next()? {
            let kind: String = row.get(3)?;
            let characters: u64 = row.get(4)?;
            let attachments: u64 = row.get(5)?;
            self.add(row, row.get(0)?, |t| {
                t.prompts += 1;
                t.steering += u64::from(kind == "steering");
                t.answers += u64::from(kind == "answer");
                t.characters += characters;
                t.attachments += attachments;
            })?;
        }
        Ok(())
    }

    fn responses(&mut self, bounds: &[&dyn rusqlite::ToSql]) -> Result<()> {
        let mut generation = Rates::default();
        let mut stmt = self.db.prepare(
            "SELECT completed, session, model, fast, compaction,
                    input, output, cached, reasoning, seconds, latency
            FROM activity_response WHERE completed >= ?1 AND completed < ?2 AND (?3 IS NULL OR model=?3)")?;
        let mut rows = stmt.query(bounds)?;
        while let Some(row) = rows.next()? {
            let compaction: bool = row.get(4)?;
            let tokens = Tokens::read(row)?;
            if self.add(row, row.get(0)?, |t| {
                t.responses += 1;
                t.tokens += tokens;
                if compaction {
                    t.compactions += tokens;
                }
            })? && !compaction
            {
                generation.record(
                    row.get(2)?,
                    row.get(3)?,
                    tokens.output,
                    row.get(9)?,
                    row.get(10)?,
                );
            }
        }
        self.report.generation = generation.finish();
        Ok(())
    }

    fn turns(&mut self, bounds: &[&dyn rusqlite::ToSql]) -> Result<()> {
        let mut durations = Vec::new();
        let mut stmt = self.db.prepare(
            "SELECT started,session,model,id,anchor,finished,outcome,effort,fast FROM activity_turn
            WHERE (started >= ?1 OR finished > ?1) AND started < ?2 AND (?3 IS NULL OR model=?3)",
        )?;
        let mut rows = stmt.query(bounds)?;
        while let Some(row) = rows.next()? {
            let started_ms = row.get(0)?;
            let finished = row.get(5)?;
            let duration = elapsed(started_ms, finished);
            let selected = self.add(row, started_ms, |t| t.turns += 1)?;
            let mut at = started_ms;
            if let Some(end) = finished {
                while at < end {
                    let date = Local.timestamp_millis_opt(at).unwrap().date_naive();
                    let until = end.min(day_start(date + Days::new(1)));
                    self.add(row, at, |t| {
                        t.working_time += Duration::from_millis((until - at) as u64)
                    })?;
                    at = until;
                }
            }
            if !selected {
                continue;
            }
            let outcome = row.get(6)?;
            let perf = &mut self.report.performance;
            if outcome == Outcome::Completed {
                let d = duration.expect("completed turn has an end");
                durations.push(d.as_secs_f64());
                perf.histogram
                    [TURN_BUCKETS_SECONDS.partition_point(|&limit| limit <= d.as_secs())] += 1;
            }
            perf.turns.push(Turn {
                id: row.get(3)?,
                session: row.get(1)?,
                anchor: row.get(4)?,
                started_ms,
                duration,
                outcome,
                model: row.get(2)?,
                effort: row.get(7)?,
                fast: row.get(8)?,
            });
        }
        let perf = &mut self.report.performance;
        perf.turns
            .sort_by_key(|turn| std::cmp::Reverse(turn.duration));
        durations.sort_unstable_by(f64::total_cmp);
        if !durations.is_empty() {
            perf.p90 = Some(Duration::from_secs_f64(
                durations[(durations.len() * 9).div_ceil(10) - 1],
            ));
            perf.median = median_sorted(&durations).map(Duration::from_secs_f64);
        }
        Ok(())
    }

    fn tools(&mut self, bounds: &[&dyn rusqlite::ToSql]) -> Result<()> {
        let mut tools = BTreeMap::<String, (ToolStats, Vec<f64>)>::new();
        let mut stmt = self.db.prepare(
            "SELECT a.started,a.session,t.model,a.name,a.finished,a.outcome
            FROM activity_tool a JOIN activity_turn t ON t.id=a.turn
            WHERE a.started >= ?1 AND a.started < ?2 AND (?3 IS NULL OR t.model=?3)",
        )?;
        let mut rows = stmt.query(bounds)?;
        while let Some(row) = rows.next()? {
            if !self.add(row, row.get(0)?, |t| t.tools += 1)? {
                continue;
            }
            let name: String = row.get(3)?;
            let (tool, samples) = tools.entry(name).or_default();
            tool.calls += 1;
            match row.get(5)? {
                Outcome::Failed => tool.failed += 1,
                Outcome::Stopped => tool.stopped += 1,
                Outcome::Interrupted => tool.interrupted += 1,
                Outcome::Running | Outcome::Completed => {}
            }
            if let Some(d) = elapsed(row.get(0)?, row.get(4)?) {
                samples.push(d.as_secs_f64());
                tool.total_time += d;
            }
        }
        self.report.performance.tools = tools
            .into_iter()
            .map(|(name, (mut stats, samples))| {
                stats.median = median(samples).map(Duration::from_secs_f64);
                (name, stats)
            })
            .collect();
        Ok(())
    }
}

impl Store {
    pub fn activity_report(&self, filter: &Filter) -> Result<Report> {
        let start = *filter.dates.start();
        let end = *filter.dates.end();
        anyhow::ensure!(start <= end, "Empty activity date range");
        let previous = start
            .checked_sub_days(Days::new((end - start).num_days() as u64 + 1))
            .ok_or_else(|| anyhow::anyhow!("Previous period outside date range"))?;
        let after = end
            .succ_opt()
            .ok_or_else(|| anyhow::anyhow!("End outside date range"))?;
        let bounds = params![day_start(previous), day_start(after), filter.model];
        let mut conn = self.read_connection()?;
        let db = conn.transaction()?;
        let mut reader = Reader {
            db: &db,
            filter,
            previous,
            sessions: HashMap::new(),
            report: Report::default(),
        };

        reader.prompts(bounds)?;
        reader.responses(bounds)?;
        reader.turns(bounds)?;
        reader.tools(bounds)?;
        let mut report = reader.report;
        if let Some(account) = &filter.limit_account {
            report.limits = super::limits::read(&db, account, day_start(start), day_start(after))?;
        }
        for day in report.calendar.values() {
            for id in day.sessions.keys() {
                if let Some(session) = reader.sessions.remove(id) {
                    report.sessions.insert(id.clone(), session);
                }
            }
        }
        Ok(report)
    }

    pub fn turn_timeline(&self, turn: &str) -> Result<Vec<Span>> {
        let mut conn = self.read_connection()?;
        let db = conn.transaction()?;
        let mut spans = Vec::new();
        let mut stmt = db.prepare(
            "SELECT completed,seconds,model,effort,fast,compaction,input,output,cached,reasoning
            FROM activity_response WHERE turn=?1",
        )?;
        let mut rows = stmt.query([turn])?;
        while let Some(row) = rows.next()? {
            let duration = Duration::from_secs_f64(row.get(1)?);
            spans.push(Span {
                started_ms: row.get::<_, i64>(0)? - duration.as_millis() as i64,
                duration: Some(duration),
                kind: SpanKind::Response {
                    model: row.get(2)?,
                    effort: row.get(3)?,
                    fast: row.get(4)?,
                    compaction: row.get(5)?,
                    tokens: Tokens::read(row)?,
                },
            });
        }
        let mut stmt = db.prepare(
            "SELECT started,finished,name,parent,outcome,call FROM activity_tool WHERE turn=?1",
        )?;
        let mut rows = stmt.query([turn])?;
        while let Some(row) = rows.next()? {
            let started_ms = row.get(0)?;
            spans.push(Span {
                started_ms,
                duration: elapsed(started_ms, row.get(1)?),
                kind: SpanKind::Tool {
                    call: row.get(5)?,
                    name: row.get(2)?,
                    parent: row.get(3)?,
                    outcome: row.get(4)?,
                },
            });
        }
        let mut stmt = db.prepare(
            "SELECT c.started,c.finished,c.session,c.outcome FROM activity_turn p
             JOIN activity_session s ON json_extract(s.child,'$.parent_id')=p.session
             JOIN activity_turn c ON c.session=s.id
             WHERE p.id=?1 AND c.started <= COALESCE(p.finished,?2)
                AND COALESCE(c.finished,?2) >= p.started
                AND p.outcome!='interrupted' AND c.outcome!='interrupted'",
        )?;
        let mut rows = stmt.query(params![turn, chrono::Utc::now().timestamp_millis()])?;
        while let Some(row) = rows.next()? {
            let started_ms = row.get(0)?;
            spans.push(Span {
                started_ms,
                duration: elapsed(started_ms, row.get(1)?),
                kind: SpanKind::Subagent {
                    session: row.get(2)?,
                    outcome: row.get(3)?,
                },
            });
        }
        spans.sort_by_key(|s| s.started_ms);
        Ok(spans)
    }
}
