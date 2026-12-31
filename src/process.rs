//! Process discovery, grouping and termination.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::process::Command;

#[derive(Clone, Debug, Default)]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub rss_kb: u64,
    pub cpu: f32,
    pub exe: String,
    pub command: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Port {
    pub number: u16,
    pub protocol: String,
}

#[derive(Clone, Debug, Default)]
pub struct Sockets {
    pub listening: BTreeSet<Port>,
    pub connections: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub processes: Vec<Process>,
    pub sockets: HashMap<u32, Sockets>,
    pub warning: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Apps,
    Ports,
    All,
}

impl View {
    pub const ALL: [View; 3] = [View::Apps, View::Ports, View::All];

    pub fn title(self) -> &'static str {
        match self {
            View::Apps => "Apps",
            View::Ports => "Ports",
            View::All => "All processes",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Memory,
    Cpu,
    Name,
    Port,
}

impl Sort {
    pub fn next(self) -> Self {
        match self {
            Sort::Memory => Sort::Cpu,
            Sort::Cpu => Sort::Name,
            Sort::Name => Sort::Port,
            Sort::Port => Sort::Memory,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Sort::Memory => "memory",
            Sort::Cpu => "cpu",
            Sort::Name => "name",
            Sort::Port => "port",
        }
    }
}

/// One line in the table: a single process, or an app with all its processes.
#[derive(Clone, Debug)]
pub struct Row {
    pub key: String,
    pub name: String,
    pub pid: u32,
    pub pids: Vec<u32>,
    pub cpu: f32,
    pub rss_kb: u64,
    pub ports: Vec<Port>,
    pub connections: usize,
    pub path: String,
    pub command: String,
}

fn run(program: &str, args: &[&str]) -> io::Result<std::process::Output> {
    Command::new(program).env("LC_ALL", "en_US.UTF-8").args(args).output()
}

fn ps(columns: &str) -> io::Result<String> {
    let output = run("ps", &["-axww", "-o", columns])?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn collect() -> Snapshot {
    // Paths and command lines both contain spaces, so each needs to be the
    // last column of its own `ps` call.
    let listing = ps("pid=,ppid=,rss=,%cpu=,comm=").and_then(|stats| {
        let commands = ps("pid=,command=")?;
        let mut processes = parse_ps(&stats, &commands);
        // Leave out the short-lived `ps` and `lsof` that rip itself spawns.
        processes.retain(|p| p.ppid != std::process::id());
        Ok(processes)
    });

    let processes = match listing {
        Ok(processes) => processes,
        Err(error) => {
            return Snapshot {
                warning: Some(format!("Cannot list processes: {error}")),
                ..Snapshot::default()
            };
        }
    };

    // lsof exits with status 1 for partial results, so only its output matters.
    let (sockets, warning) = match run("lsof", &["-nP", "-i", "-FpPnT"]) {
        Ok(output) => (parse_lsof(&String::from_utf8_lossy(&output.stdout)), None),
        Err(error) => (HashMap::new(), Some(format!("Ports unavailable: {error}"))),
    };

    Snapshot {
        processes,
        sockets,
        warning,
    }
}

fn take_field(line: &str) -> (&str, &str) {
    let line = line.trim_start();
    match line.find(char::is_whitespace) {
        Some(end) => (&line[..end], line[end..].trim_start()),
        None => (line, ""),
    }
}

fn parse_ps(stats: &str, commands: &str) -> Vec<Process> {
    let commands: HashMap<u32, &str> = commands
        .lines()
        .filter_map(|line| {
            let (pid, command) = take_field(line);
            Some((pid.parse().ok()?, command.trim_end()))
        })
        .collect();

    stats
        .lines()
        .filter_map(|line| {
            let (pid, rest) = take_field(line);
            let (ppid, rest) = take_field(rest);
            let (rss, rest) = take_field(rest);
            let (cpu, exe) = take_field(rest);
            let pid = pid.parse().ok()?;
            let exe = exe.trim_end().to_string();
            Some(Process {
                pid,
                ppid: ppid.parse().ok()?,
                rss_kb: rss.parse().ok()?,
                cpu: cpu.parse().unwrap_or(0.0),
                command: commands.get(&pid).map_or_else(|| exe.clone(), |c| c.to_string()),
                exe,
            })
        })
        .collect()
}

#[derive(Default)]
struct SocketRecord {
    protocol: String,
    address: String,
    state: String,
}

impl SocketRecord {
    fn flush(&mut self, pid: Option<u32>, sockets: &mut HashMap<u32, Sockets>) {
        let record = std::mem::take(self);
        let Some(pid) = pid else { return };
        if record.address.is_empty() {
            return;
        }
        if record.address.contains("->") {
            sockets.entry(pid).or_default().connections += 1;
            return;
        }
        let listening = record.protocol == "UDP" || record.state == "LISTEN";
        let number = record.address.rsplit(':').next().and_then(|p| p.parse().ok());
        if let (true, Some(number)) = (listening, number) {
            sockets.entry(pid).or_default().listening.insert(Port {
                number,
                protocol: record.protocol,
            });
        }
    }
}

fn parse_lsof(output: &str) -> HashMap<u32, Sockets> {
    let mut sockets = HashMap::new();
    let mut pid = None;
    let mut record = SocketRecord::default();

    for line in output.lines() {
        let mut chars = line.chars();
        let Some(field) = chars.next() else { continue };
        let value = chars.as_str();
        match field {
            'p' => {
                record.flush(pid, &mut sockets);
                pid = value.parse().ok();
            }
            'f' => record.flush(pid, &mut sockets),
            'P' => record.protocol = value.to_string(),
            'n' => record.address = value.to_string(),
            'T' => {
                if let Some(state) = value.strip_prefix("ST=") {
                    record.state = state.to_string();
                }
            }
            _ => {}
        }
    }
    record.flush(pid, &mut sockets);
    sockets
}

/// The outermost `.app` bundle of an executable: (bundle path, app name).
fn bundle(exe: &str) -> Option<(&str, &str)> {
    let end = exe.find(".app/")?;
    let path = &exe[..end + 4];
    let name = exe[..end].rsplit('/').next()?;
    Some((path, name))
}

/// Apps a person opened, as opposed to macOS services and background agents.
fn is_user_app(bundle_path: &str) -> bool {
    bundle_path.ends_with("/CoreServices/Finder.app")
        || !(bundle_path.contains("/Library/") || bundle_path.starts_with("/usr/"))
}

fn base_name(exe: &str) -> &str {
    let name = exe.rsplit('/').next().unwrap_or(exe);
    if name.is_empty() { exe } else { name }
}

fn make_row(key: String, name: String, path: String, members: &[&Process], snap: &Snapshot) -> Row {
    let pids: HashSet<u32> = members.iter().map(|p| p.pid).collect();
    // The lead process is the oldest one whose parent is outside the group.
    let lead = members
        .iter()
        .filter(|p| !pids.contains(&p.ppid))
        .min_by_key(|p| p.pid)
        .unwrap_or(&members[0]);

    let mut ports = BTreeSet::new();
    let mut connections = 0;
    for process in members {
        if let Some(sockets) = snap.sockets.get(&process.pid) {
            ports.extend(sockets.listening.iter().cloned());
            connections += sockets.connections;
        }
    }

    let mut ordered: Vec<u32> = pids.iter().copied().collect();
    ordered.sort_unstable();

    Row {
        key,
        name,
        pid: lead.pid,
        pids: ordered,
        cpu: members.iter().map(|p| p.cpu).sum(),
        // Shared pages are counted once per process, so app totals are approximate.
        rss_kb: members.iter().map(|p| p.rss_kb).sum(),
        ports: ports.into_iter().collect(),
        connections,
        path,
        command: lead.command.clone(),
    }
}

pub fn rows(snap: &Snapshot, view: View, sort: Sort, filter: &str) -> Vec<Row> {
    let mut groups: BTreeMap<String, (String, String, Vec<&Process>)> = BTreeMap::new();

    for process in &snap.processes {
        let app = bundle(&process.exe);
        let (key, name, path) = match (view, app) {
            (View::Apps, Some((path, name))) if is_user_app(path) => {
                (path.to_string(), name, path)
            }
            (View::Apps, _) => continue,
            (View::Ports, Some((path, name))) => (path.to_string(), name, path),
            _ => (
                format!("pid:{}", process.pid),
                base_name(&process.exe),
                process.exe.as_str(),
            ),
        };
        groups
            .entry(key)
            .or_insert_with(|| (name.to_string(), path.to_string(), Vec::new()))
            .2
            .push(process);
    }

    let needle = filter.to_lowercase();
    let mut rows: Vec<Row> = groups
        .into_iter()
        .map(|(key, (name, path, members))| make_row(key, name, path, &members, snap))
        .filter(|row| view != View::Ports || !row.ports.is_empty())
        .filter(|row| matches(row, &needle))
        .collect();

    let first_port = |row: &Row| row.ports.first().map_or(u32::MAX, |p| u32::from(p.number));
    rows.sort_by(|a, b| {
        match sort {
            Sort::Memory => b.rss_kb.cmp(&a.rss_kb),
            Sort::Cpu => b.cpu.total_cmp(&a.cpu),
            Sort::Name => std::cmp::Ordering::Equal,
            Sort::Port => first_port(a).cmp(&first_port(b)),
        }
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.pid.cmp(&b.pid))
    });
    // A search should select what is named that way, ahead of processes that
    // merely mention it in their arguments.
    if !needle.is_empty() {
        rows.sort_by_key(|row| !row.name.to_lowercase().contains(&needle));
    }
    rows
}

/// `needle` must be lowercase. `:3000` matches a port exactly.
fn matches(row: &Row, needle: &str) -> bool {
    if let Some(port) = needle.strip_prefix(':') {
        return port.is_empty() || row.ports.iter().any(|p| p.number.to_string() == port);
    }
    row.name.to_lowercase().contains(needle)
        || row.command.to_lowercase().contains(needle)
        || row.pids.iter().any(|pid| pid.to_string() == needle)
        || row.ports.iter().any(|p| p.number.to_string().contains(needle))
}

/// The given processes plus all their descendants, parents before children.
/// Refuses anything that would take down rip or the terminal hosting it.
pub fn kill_targets(pids: &[u32], processes: &[Process], own_pid: u32) -> Result<Vec<u32>, String> {
    let parents: HashMap<u32, u32> = processes.iter().map(|p| (p.pid, p.ppid)).collect();

    let mut protected = HashSet::from([0, 1]);
    let mut current = own_pid;
    while current > 1 && protected.insert(current) {
        current = parents.get(&current).copied().unwrap_or(0);
    }

    let mut targets: Vec<u32> = Vec::new();
    let mut seen = HashSet::new();
    for &pid in pids {
        if parents.contains_key(&pid) && seen.insert(pid) {
            targets.push(pid);
        }
    }
    let mut index = 0;
    while index < targets.len() {
        let parent = targets[index];
        for child in processes.iter().filter(|p| p.ppid == parent) {
            // rip's own helper commands may show up as our children.
            if child.pid != own_pid && seen.insert(child.pid) {
                targets.push(child.pid);
            }
        }
        index += 1;
    }

    if targets.iter().any(|pid| protected.contains(pid)) {
        return Err("that would kill rip, its terminal, or the system".into());
    }
    if targets.is_empty() {
        return Err("it has already exited".into());
    }
    Ok(targets)
}

/// Signals every target, carrying on past failures. Returns the number signalled.
pub fn signal(targets: &[u32], force: bool) -> Result<usize, String> {
    let flag = if force { "-KILL" } else { "-TERM" };
    let mut sent = 0;
    let mut failure = None;
    for pid in targets {
        match Command::new("kill")
            .env("LC_ALL", "C")
            .args([flag, &pid.to_string()])
            .output()
        {
            Ok(output) if output.status.success() => sent += 1,
            Ok(output) => {
                let error = String::from_utf8_lossy(&output.stderr);
                if !error.contains("No such process") {
                    failure = Some(format!("PID {pid}: {}", error.trim()));
                }
            }
            Err(error) => failure = Some(error.to_string()),
        }
    }
    match failure {
        Some(failure) => Err(format!("signalled {sent}, failed on {failure} (try sudo)")),
        None => Ok(sent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, ppid: u32, exe: &str) -> Process {
        Process {
            pid,
            ppid,
            rss_kb: 100,
            exe: exe.into(),
            command: exe.into(),
            ..Process::default()
        }
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            processes: vec![
                process(10, 1, "/Applications/Visual Studio Code.app/Contents/MacOS/Electron"),
                process(
                    11,
                    10,
                    "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app/Contents/MacOS/Code Helper",
                ),
                process(20, 1, "/System/Library/CoreServices/Dock.app/Contents/MacOS/Dock"),
                process(30, 1, "/opt/homebrew/bin/node"),
            ],
            ..Snapshot::default()
        }
    }

    #[test]
    fn keeps_spaces_in_paths_and_commands() {
        let parsed = parse_ps(
            "  42  1 2048  3.5 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome\n",
            "  42 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome --flag\n",
        );
        assert_eq!(parsed[0].exe, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
        assert!(parsed[0].command.ends_with("Chrome --flag"));
        assert_eq!(parsed[0].rss_kb, 2048);
    }

    #[test]
    fn separates_listeners_from_connections() {
        let sockets = parse_lsof(
            "p1\nf3\nPTCP\nn*:3000\nTST=LISTEN\nf4\nPTCP\nn[::1]:3000\nTST=LISTEN\n\
             f5\nPTCP\nn10.0.0.2:5000->1.1.1.1:443\nTST=ESTABLISHED\nf6\nPTCP\nn*:4000\nTST=CLOSED\n\
             p2\nf3\nPUDP\nn*:5353\nf4\nPUDP\nn*:*\n",
        );
        assert_eq!(sockets[&1].listening.len(), 1);
        assert_eq!(sockets[&1].connections, 1);
        assert_eq!(sockets[&2].listening.len(), 1);
    }

    #[test]
    fn lists_apps_without_sockets_as_one_row_each() {
        let apps = rows(&snapshot(), View::Apps, Sort::Name, "");
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Visual Studio Code");
        assert_eq!(apps[0].pids, vec![10, 11]);
        assert_eq!(apps[0].pid, 10);
        assert_eq!(rows(&snapshot(), View::All, Sort::Name, "").len(), 4);
    }

    #[test]
    fn ranks_name_matches_above_argument_matches() {
        let mut snap = snapshot();
        snap.processes.push(Process {
            command: "sh -c 'node server.js'".into(),
            rss_kb: 9999,
            ..process(40, 1, "/bin/sh")
        });
        let found = rows(&snap, View::All, Sort::Memory, "node");
        assert_eq!(found.iter().map(|r| r.pid).collect::<Vec<_>>(), vec![30, 40]);
    }

    #[test]
    fn protects_own_ancestors() {
        let processes = vec![process(5, 1, "term"), process(6, 5, "sh"), process(7, 6, "rip")];
        assert!(kill_targets(&[5], &processes, 7).is_err());
        assert!(kill_targets(&[1], &processes, 7).is_err());
        assert!(kill_targets(&[99], &processes, 7).is_err());
    }

    #[test]
    fn includes_descendants_parents_first() {
        let targets = kill_targets(&[10], &snapshot().processes, 999).unwrap();
        assert_eq!(targets, vec![10, 11]);
    }
}
