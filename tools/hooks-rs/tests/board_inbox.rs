mod common;

use common::{age, hook, run, write, LeadRepo};

const FIRST: &str = "GRANT? w-1 aaa first call\n";
const SECOND: &str = "GRANT? w-2 bbb second call\n";

/// Write `text` as the inbox, then return what `board --inbox` prints.
fn read_inbox(fixture: &LeadRepo, text: &str) -> String {
    write(&fixture.tmp.path().join("work/lead-inbox.txt"), text);
    let out = fixture.board(&["--inbox"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    out.stdout
}

#[test]
fn shows_each_inbox_line_once() {
    let fixture = LeadRepo::new("inbox-once");
    assert_eq!(read_inbox(&fixture, FIRST), FIRST);
    assert_eq!(read_inbox(&fixture, FIRST), "");
    assert_eq!(read_inbox(&fixture, &format!("{FIRST}{SECOND}")), SECOND);
}

#[test]
fn leaves_a_half_written_line_unread() {
    let fixture = LeadRepo::new("inbox-partial");
    let partial = format!("{FIRST}GRANT? w-2");
    assert_eq!(read_inbox(&fixture, &partial), FIRST);
    assert_eq!(read_inbox(&fixture, &format!("{FIRST}{SECOND}")), SECOND);
}

#[test]
fn starts_over_on_an_inbox_that_was_cut_or_replaced() {
    let fixture = LeadRepo::new("inbox-replaced");
    read_inbox(&fixture, &format!("{FIRST}{SECOND}"));
    assert_eq!(read_inbox(&fixture, SECOND), SECOND);
    let longer = "GRANT? w-3 ccc a third call that is longer\n";
    assert_eq!(read_inbox(&fixture, longer), longer);
}

#[test]
fn hides_a_request_that_closed_and_repeats_of_an_open_one() {
    let fixture = LeadRepo::new("inbox-closed");
    let requests = fixture.tmp.path().join("work/requests");
    let [open, stale, granted] = ["a", "b", "c"].map(|c| c.repeat(64));
    for id in [&open, &stale] {
        write(&requests.join(format!("{id}.json")), "{}\n");
    }
    age(&requests.join(format!("{stale}.json")), 31);
    let line = |id: &str| format!("GRANT? w-1 {id} a call\n");
    let merged = "MERGED 7 feature/issue-7 abc\n";
    let text = [line(&open), line(&stale), line(&granted), line(&open)].concat() + merged;
    assert_eq!(read_inbox(&fixture, &text), line(&open) + merged);
}

/// Send `w-1`'s withdrawal of `id` through the hook a worker session runs.
fn withdraw(fixture: &LeadRepo, id: &str) {
    let line = format!("w-1 WITHDRAW id={id}");
    let payload = serde_json::json!({"tool_name": "SendMessage", "tool_input": {"message": line}});
    let mut command = hook("message-form");
    command
        .env("AGENT_WORKER", "w-1")
        .env("AGENT_WORK", fixture.tmp.path().join("work"));
    let sent = run(&mut command, &payload.to_string());
    assert_eq!(
        (sent.code, sent.stdout.as_str()),
        (0, ""),
        "{}",
        sent.stderr
    );
}

#[test]
fn a_request_withdrawn_before_or_after_its_read_is_not_shown() {
    let fixture = LeadRepo::new("inbox-withdrawn");
    let requests = fixture.tmp.path().join("work/requests");
    let [unread, read] = ["a", "b"].map(|c| c.repeat(64));
    let line = |id: &str| format!("GRANT? w-1 {id} a call\n");
    let record = |id: &str| {
        let file = requests.join(format!("{id}.json"));
        write(&file, "{\"worker\": \"w-1\"}\n");
    };
    record(&unread);
    record(&read);
    let mut text = line(&read);
    assert_eq!(read_inbox(&fixture, &text), line(&read));
    withdraw(&fixture, &read);
    assert!(!requests.join(format!("{read}.json")).exists());
    withdraw(&fixture, &unread);
    text += &line(&unread);
    assert_eq!(read_inbox(&fixture, &text), "");
    // A retried call records the request again, under the same id.
    record(&read);
    text += &line(&read);
    assert_eq!(read_inbox(&fixture, &text), line(&read));
}

#[test]
fn drops_control_characters_from_a_line() {
    let fixture = LeadRepo::new("inbox-control");
    assert_eq!(read_inbox(&fixture, "a\u{1b}[2Jb\n"), "a[2Jb\n");
}

#[test]
fn prints_nothing_without_an_inbox_and_reads_no_github() {
    let fixture = LeadRepo::new("inbox-absent");
    let out = fixture.board(&["--inbox"]);
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    assert!(!fixture.tmp.path().join("gh/calls").exists());
}

#[test]
fn reads_only_the_state_directory_of_its_own_checkout() {
    let fixture = LeadRepo::new("inbox-two-checkouts");
    let home = fixture.tmp.path().join("home");
    let origin = fixture.tmp.path().join("origin.git");
    let other = fixture.tmp.path().join("other");
    common::git(
        fixture.tmp.path(),
        &["clone", "-q", &origin.display().to_string(), "other"],
    );
    write(
        &home.join(".agent-work/repo/lead-inbox.txt"),
        "GRANT? w-1 aaa this checkout\n",
    );
    write(
        &home.join(".agent-work/other/lead-inbox.txt"),
        "GRANT? w-9 zzz the other checkout\n",
    );
    let read = |dir: &std::path::Path| {
        let mut command = fixture.board_command(&["--inbox"]);
        command
            .current_dir(dir)
            .env_remove("AGENT_WORK")
            .env("HOME", &home);
        common::run(&mut command, "")
    };
    let mine = read(&fixture.repo);
    assert_eq!(mine.code, 0, "{}", mine.stderr);
    assert_eq!(mine.stdout, "GRANT? w-1 aaa this checkout\n");
    // The first read moved only its own checkout's mark.
    assert!(home.join(".agent-work/repo/lead-inbox.read").exists());
    assert!(!home.join(".agent-work/other/lead-inbox.read").exists());
    let theirs = read(&other);
    assert_eq!(theirs.code, 0, "{}", theirs.stderr);
    assert_eq!(theirs.stdout, "GRANT? w-9 zzz the other checkout\n");
    let again = read(&fixture.repo);
    assert_eq!(
        (again.code, again.stdout.as_str()),
        (0, ""),
        "{}",
        again.stderr
    );
}
