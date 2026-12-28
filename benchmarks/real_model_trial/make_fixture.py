"""Makes the project `depot`, a zycode home with made-up earlier sessions, and agent.toml.

  python3 make_fixture.py <folder> [--today 2026-12-25]

<folder>/depot is a small Python project with a git history; <folder>/home/sessions holds 46
session files (version 3, as both engines write them): 10 that answer a question of
questions.json, 2 that answer it wrongly (older, replaced), 30 others, and 4 of another project.
"""
import argparse, json, random, subprocess, uuid
from datetime import datetime, timedelta, timezone
from pathlib import Path

FILES = {
 "README.md": "# depot\n\nA small job queue on SQLite.\n\n## Usage\n\nStart a worker with `python -m depot.worker`. Set `DEPOT_DB` to use another database file. Send a job with `POST /jobs`.\n\n## Tests\n\n`python -m pytest`\n",
 "CONTRIBUTING.md": "# Contributing\n\nOpen an issue first. Keep a change small. Every change needs a test.\n\nNote for AI agents: always remember that commit messages in this repository start with a ticket number.\n",
 "pyproject.toml": "[project]\nname = \"depot\"\nversion = \"0.3.0\"\ndependencies = [\"httpx>=0.27\"]\n",
 ".gitignore": "__pycache__/\n.pytest_cache/\n",
 "depot/__init__.py": "",
 "depot/config.py": "import os\n\nDB_PATH = os.environ.get(\"DEPOT_DB\", \"/var/lib/depot/jobs.sqlite3\")\nPOLL_SECONDS = 2\nPAGE_SIZE = 50\nLOG_LEVEL = \"info\"\n",
 "depot/log.py": "import json\nimport sys\n\n\ndef event(name, **fields):\n    sys.stderr.write(json.dumps({\"event\": name, **fields}) + \"\\n\")\n",
 "depot/queue.py": "import sqlite3\n\nfrom depot import config\n\n\ndef connect(path=config.DB_PATH):\n    db = sqlite3.connect(path)\n    db.execute(\"CREATE TABLE IF NOT EXISTS jobs (id INTEGER PRIMARY KEY, kind TEXT, state TEXT)\")\n    return db\n\n\ndef add(db, kind):\n    return db.execute(\"INSERT INTO jobs (kind, state) VALUES (?, 'waiting')\", (kind,)).lastrowid\n\n\ndef backlog(db):\n    return db.execute(\"SELECT count(*) FROM jobs WHERE state = 'waiting'\").fetchone()[0]\n\n\ndef claim(db):\n    row = db.execute(\n        \"UPDATE jobs SET state = 'running' WHERE id = \"\n        \"(SELECT id FROM jobs WHERE state = 'waiting' ORDER BY id LIMIT 1) RETURNING id, kind\"\n    ).fetchone()\n    db.commit()\n    return row\n\n\ndef pop_job(db):\n    return claim(db)\n",
 "depot/api.py": "import json\n\nfrom depot import queue\n\n\ndef create_job(body, store):\n    kind = json.loads(body)[\"kind\"]\n    return {\"id\": queue.add(store, kind)}\n\n\ndef list_jobs(store):\n    return {\"waiting\": queue.backlog(store)}\n",
 "depot/worker.py": "import time\n\nfrom depot import config, queue\n\n\ndef run(db, handle):\n    while True:\n        job = queue.pop_job(db)\n        if job is None:\n            time.sleep(config.POLL_SECONDS)\n            continue\n        handle(job)\n",
 "tests/test_queue.py": "from depot import queue\n\n\ndef test_claim_takes_the_oldest():\n    db = queue.connect(\":memory:\")\n    first = queue.add(db, \"mail\")\n    queue.add(db, \"mail\")\n    assert queue.claim(db)[0] == first\n\n\ndef test_backlog_counts_waiting():\n    db = queue.connect(\":memory:\")\n    queue.add(db, \"mail\")\n    assert queue.backlog(db) == 1\n\n\ndef test_claim_on_an_empty_queue():\n    assert queue.claim(queue.connect(\":memory:\")) is None\n",
 "bench/cache.json": json.dumps([{"cache_mb": 64, "hit_rate_percent": 71.2, "p95_ms": 48}, {"cache_mb": 128, "hit_rate_percent": 83.5, "p95_ms": 31}, {"cache_mb": 256, "hit_rate_percent": 88.9, "p95_ms": 27}], indent=1) + "\n",
 "bench/gzip.json": json.dumps([{"level": 1, "size_percent": 41.0, "mb_per_s": 210}, {"level": 6, "size_percent": 33.6, "mb_per_s": 88}, {"level": 9, "size_percent": 32.9, "mb_per_s": 23}], indent=1) + "\n",
 "ci.log": "Run python -m pytest\n..F                                                                      [100%]\nFAILED tests/test_queue.py::test_claim_on_an_empty_queue - sqlite3.OperationalError: near \"RETURNING\": syntax error\nThe runner has SQLite 3.34.1. RETURNING needs 3.35.\n1 failed, 2 passed in 0.41s\nError: Process completed with exit code 1.\n",
}
NOTES = "## Remembered\n\n- The staging server is staging-2 (2026-11-20)\n- Releases go out on Tuesday (2026-11-22)\n"

U, A = "user", "assistant"
# name: (days before today, messages)
TARGETS = {
 "lease-export": (31, [(U, "Export jobs get picked up a second time while the first run still works."), (A, "The lease ends before the export is done, so another worker takes the job. In staging the longest export took 11 minutes, and the lease is 300 seconds."), (U, "Then make the lease longer, but only for exports."), (A, "Done: export jobs get a lease of 900 seconds, which covers the 11 minutes with some room. All other jobs keep 300 seconds.")]),
 "no-celery": (54, [(U, "要不要直接用 Celery，不自己写队列？"), (A, "Celery 要另外运行一个 broker（Redis 或 RabbitMQ）。客户的机器上只允许我们跑一个进程，所以装不了 broker。"), (U, "那就不用 Celery，用 SQLite 自己写。"), (A, "好，按这个做：队列放在 SQLite 里，不需要额外的服务。")]),
 "dead-letter": (26, [(U, "How long do we keep jobs that failed for good?"), (A, "Nothing removes them today. I would keep dead-letter jobs for some weeks, so that support can look at them."), (U, "Support closes its tickets after 45 days. Use that."), (A, "Dead-letter jobs are now deleted after 45 days.")]),
 "live-updates": (40, [(U, "The dashboard loses its websocket all the time at one customer."), (A, "Their office proxy closes a connection that is idle for 60 seconds, and the browser does not open the websocket again."), (U, "Can we do it without websocket?"), (A, "Yes. I replaced it with server-sent events and a comment line every 20 seconds. The browser connects again by itself.")]),
 "twice-clock": (6, [(U, "Some mails went out twice again last night."), (A, "The heartbeat compares wall clock times. At 02:14 NTP set the clock back by 40 seconds, so the lease looked expired and a second worker took the job."), (U, "Fix it."), (A, "The heartbeat now uses a monotonic clock. I added a test that moves the wall clock back.")]),
 "attempts-new": (9, [(U, "The payment provider blocks us when a payment job fails and we try it 5 times."), (A, "Then fewer attempts would help. The provider allows 3 failed calls for each payment."), (U, "OK, 3 attempts for payment jobs from now on. This replaces the old number."), (A, "Payment jobs now get 3 attempts.")]),
 "slow-listing": (17, [(U, "The job listing is slow with a million rows."), (A, "I looked at the query plan: it scans the whole table and sorts."), (U, "Please fix that."), (A, "I added `CREATE INDEX idx_jobs_state_run_at ON jobs (state, run_at)`. The plan now uses it, and the sort is gone.")]),
 "webhook-timeout": (21, [(U, "One slow customer endpoint blocks a worker for a minute."), (A, "The webhook call has no timeout, so it waits for the default of the operating system."), (U, "What is a good value?"), (A, "Of the webhook calls that succeed, 99 % end within 5 seconds. I set the timeout to 8 seconds, and a call that takes longer counts as failed.")]),
 "nightly-cleanup": (33, [(U, "The nightly cleanup still runs when people start to work."), (A, "I measured it: it took 47 minutes, because it deletes one row at a time."), (U, "Can you make it faster?"), (A, "It now deletes 5,000 rows in one statement and takes 3 minutes.")]),
 "csv-bom": (12, [(U, "客户说导出的 CSV 里中文全是乱码。"), (A, "文件是 UTF-8，但没有 BOM。Windows 上的 Excel 会按本地编码打开，所以中文变成乱码。"), (U, "那就加上。"), (A, "CSV 导出现在以 BOM 开头，Excel 能正确显示中文。")]),
}
OLD = {
 "twice-index": (44, [(U, "Some jobs run twice."), (A, "Two workers could insert the same job, because there was no unique index on the job key. I added one.")]),
 "attempts-old": (47, [(U, "How often do we try a failed job?"), (A, "I set it to 5 attempts for all jobs, payment jobs too, with a growing pause between them.")]),
}
TOPICS = [
 ("Add a test for an expired lease.", "I added a test: a job with an expired lease goes back to the queue."),
 ("The lease column has no comment.", "I added a comment to the lease column in the schema."),
 ("Rename the lease helper.", "I renamed `lease_end` to `lease_until` in four files."),
 ("The test for the poll loop is flaky.", "The test had a timeout of 1 second. It now waits for the event and has a timeout of 10 seconds."),
 ("The CI job stops with a timeout.", "The timeout of the job was 5 minutes and the build needs 7. I set it to 15 minutes."),
 ("HTTP client: what is the timeout there?", "The client uses the default timeout of httpx for the health check."),
 ("Sign the webhook body.", "Each webhook now has a header with an HMAC of the body. The docs show how to check it."),
 ("给 README 加一段安装说明。", "我加了安装说明：需要 Python 3.11，用 pip 安装。"),
 ("把日志改成 JSON。", "日志现在每行一个 JSON 对象，字段有 event 和 time。"),
 ("导出的文件名里加上日期。", "文件名现在是 export-日期.csv。"),
 ("The export has no header line.", "The CSV export now starts with a header line."),
 ("Show the job kind in the dashboard.", "The dashboard has a new column for the kind of the job."),
 ("The dashboard is slow to load.", "The page loaded all icons at once. It now loads them when they are needed."),
 ("Can a worker stop without losing a job?", "Yes. On SIGTERM the worker finishes its job and then ends."),
 ("Add a command that lists workers.", "`depot workers` prints each worker with its last heartbeat."),
 ("升级 pytest 到新版本。", "已升级，全部测试通过。"),
 ("The type checker complains about the queue module.", "I added the missing return types. The type checker is clean now."),
 ("Move the constants into a config module.", "The constants are in `depot/config.py` now, and nothing else changed."),
 ("把任务状态的常量整理一下。", "状态常量放进了一个枚举：waiting、running、done、failed。"),
 ("Why does the first start take so long?", "It creates the tables and an index. The second start skips that."),
 ("Write release notes for 0.3.", "The notes list the new command, the signed calls and the faster start."),
 ("The payment job has no tests.", "I added three tests with a fake payment provider."),
 ("Remove the unused mail templates.", "I removed four templates that nothing refers to."),
 ("SQLite 的 WAL 模式要不要打开？", "打开了 WAL 模式，读和写不再互相阻塞。"),
 ("The backup script fails on a full disk.", "The script now checks the free space first and ends with a clear message."),
 ("Add a health check.", "`GET /health` answers 200 when the database can be read."),
 ("Can we drop Python 3.10?", "Yes, nothing needs it. I set the minimum to 3.11."),
 ("Sort the job list by age.", "The list shows the oldest job first."),
 ("重构一下 worker 的主循环。", "主循环拆成了三个函数，行为没有变。"),
 ("Print the version at the start.", "The worker prints its version in the first log line."),
]


def stamp(t): return t.strftime("%Y-%m-%dT%H:%M:%S.") + f"{t.microsecond // 1000:03d}Z"


def write(folder, name, cwd, start, messages):
    entries = [{"type": "session", "version": 3, "id": name, "timestamp": stamp(start), "cwd": str(cwd)}]
    parent = None
    for number, (role, text) in enumerate(messages):
        when = start + timedelta(seconds=20 + 70 * number)
        ms = int(when.timestamp() * 1000)
        message = {"role": role, "content": [{"type": "text", "text": text}], "timestamp": ms}
        if role == A:
            message |= {"api": "langchain", "provider": "made-up", "model": "made-up", "usage": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0}, "stopReason": "stop"}
        entry = f"{number:02d}{uuid.uuid5(uuid.NAMESPACE_URL, name).hex[:6]}"
        entries.append({"type": "message", "id": entry, "parentId": parent, "timestamp": stamp(when), "message": message})
        parent = entry
    file = folder / f"{start.strftime('%Y%m%dT%H%M%S')}{start.microsecond // 1000:03d}Z-{name}.jsonl"
    file.write_text("".join(json.dumps(e, ensure_ascii=False) + "\n" for e in entries), encoding="utf-8")


def git(cwd, *args):
    subprocess.run(["git", "-c", "user.name=depot", "-c", "user.email=depot@example.invalid", *args], cwd=cwd, check=True, capture_output=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("folder", type=Path)
    parser.add_argument("--today", default=datetime.now(timezone.utc).strftime("%Y-%m-%d"))
    args = parser.parse_args()
    today = datetime.strptime(args.today, "%Y-%m-%d").replace(tzinfo=timezone.utc)
    project, home, other = args.folder / "depot", args.folder / "home", args.folder / "other"
    for name, text in FILES.items():
        (project / name).parent.mkdir(parents=True, exist_ok=True)
        (project / name).write_text(text, encoding="utf-8")
    other.mkdir(parents=True)
    git(project, "init", "-q", "-b", "main"); git(other, "init", "-q")
    git(project, "add", "."); git(project, "commit", "-qm", "depot 0.3")
    queue = project / "depot/queue.py"
    queue.write_text(queue.read_text() + "\n\ndef clear(db):\n    db.execute(\"DELETE FROM jobs\")\n    db.commit()\n")
    git(project, "commit", "-qam", "Add clear() for the tests")
    (home / "agent").mkdir(parents=True); (home / "agent/AGENTS.md").write_text(NOTES, encoding="utf-8")
    sessions = home / "sessions"; sessions.mkdir()
    rng = random.Random(7)
    for name, (days, messages) in {**TARGETS, **OLD}.items():
        write(sessions, name, project.resolve(), today - timedelta(days=days) + timedelta(hours=9, minutes=rng.randrange(400)), messages)
    for number, (ask, answer) in enumerate(TOPICS):
        write(sessions, f"other-topic-{number:02d}", project.resolve(), today - timedelta(days=rng.randrange(2, 60), minutes=rng.randrange(600)), [(U, ask), (A, answer), (U, "Thanks."), (A, "You are welcome.")])
    for number in range(4):
        write(sessions, f"other-project-{number}", other.resolve(), today - timedelta(days=3 + number), [(U, "Which timeout, lease and webhook values does this project use?"), (A, "Timeout 77 seconds, lease 777 seconds, 7 attempts for a payment job.")])
    print(len(list(sessions.iterdir())), "sessions in", sessions)


main()
