# Pelican complex benchmark

This benchmark measures how well a model follows a long and hard prompt. The prompt asks for one large SVG picture. The picture shows an airliner, a pelican on a bicycle, and a chain of objects that carry each other. The prompt also holds a candy puzzle and about 30 small tasks. The tasks are logic, arithmetic, counting and drawing rules. The prompt is in Chinese.

The benchmark scores the SVG source with a fixed rubric (42 checks, 103 points). Then it scores your hidden reference pictures with the same rubric, and it compares the scores.

The [Pelican on a bicycle](PELCAN-BICYCLE.md) test is simpler. It checks only the structure of an SVG. This benchmark checks the content: the answers, the counts and the drawing rules.

Code: `packages/pi-agent-cli/pi_agent_cli/benchmarks/pelican_complex/`. Prompt: `prompt.txt` in the same folder.

## How a run works

1. The runner reads the names of the hidden pictures. It opens no file.
2. The runner sends the prompt to the model.
3. The model answers. In `agent` mode, the model can also use tools.
4. The runner takes the SVG out of the answer. It scores the SVG source.
5. The runner opens the hidden pictures. It scores them with the same rubric and compares the scores.
6. The runner writes a report.

Only step 5 opens a hidden picture.

## Run it

Use a pi home that has a model in `agent.toml`. Name the hidden pictures in `PELICAN_COMPLEX_REFS`:

```powershell
$env:PELICAN_COMPLEX_REFS = 'C:\path\to\the\hidden\pictures'
.venv\Scripts\python.exe -m pi_agent_cli.benchmarks.pelican_complex
```

Use `--help` to see all options. An option wins over its environment variable.

To score an answer that you saved (a reply, or an SVG file), use `--score`. No model runs. Set `PELICAN_COMPLEX_REFS` to get the comparison.

```powershell
.venv\Scripts\python.exe -m pi_agent_cli.benchmarks.pelican_complex --score reply.txt
```

To run the benchmark with pytest and a real model, give `-m real_llm` and set `PELICAN_COMPLEX_REFS`. Without both, pytest skips the test. A run takes minutes and uses the tokens of the model. The pytest run removes `ZYCODE_HOME` and `PI_HOME` from the environment, so name the home in `PELICAN_COMPLEX_HOME`.

```powershell
$env:PELICAN_COMPLEX_REFS = 'C:\path\to\the\hidden\pictures'
$env:PELICAN_COMPLEX_HOME = "$HOME\.zycode"
.venv\Scripts\python.exe -m pytest -m real_llm -s packages/pi-agent-cli/tests/test_pelican_complex_real_llm.py
```

The test skips when the home has no usable model. It fails when the run is void or does not pass.

### Settings

| Variable | Option | Default | Meaning |
| :--- | :--- | :--- | :--- |
| `PELICAN_COMPLEX_REFS` | `--refs` | none | The hidden pictures: SVG files, or folders of SVG files. Separate the entries with the path separator of the system (`;` on Windows, `:` on Linux and macOS). The benchmark uses 8 files at most. |
| `PELICAN_COMPLEX_MODE` | `--mode` | `model` | `model` or `agent`. See "Modes". |
| `PELICAN_COMPLEX_MODEL` | `--model` | the default model of `agent.toml` | The id of a model in `agent.toml`. |
| `PELICAN_COMPLEX_THINKING` | `--thinking` | the level in `agent.toml` | `off`, `minimal`, `low`, `medium`, `high`, `xhigh` or `max`. |
| `PELICAN_COMPLEX_TIMEOUT` | `--timeout` | 3600 | The limit for the whole run, in seconds. |
| `PELICAN_COMPLEX_MAX_TOKENS` | `--max-tokens` | none | The limit for each answer. Without it, the default of the model applies. A long picture can need tens of thousands of tokens. |
| `PELICAN_COMPLEX_OUT` | `--out` | a new folder in the home (see "The report") | The folder for the report files. |
| `PELICAN_COMPLEX_MIN_SCORE` | `--min-score` | 0 | The run fails when the score is lower than this percent. |
| `PELICAN_COMPLEX_HOME` | `--home` | the usual pi home | The pi home with `agent.toml` and `local.env`. |

### Exit codes

| Code | Meaning |
| ---: | :--- |
| 0 | The run passed. |
| 1 | The run did not pass: it has no SVG, it failed or timed out, or the score is lower than `--min-score`. |
| 2 | A setting is wrong, or the run cannot start (no model, no key, a hidden file that is not there). The code is also 2 when the report cannot be written and the run passed. |
| 3 | The run is void. It met a hidden picture (see "The hidden pictures"). |

### A stream that stops

A long picture needs minutes of work. A provider can stop its stream before the answer is complete. Three cases happened in live runs:

- The provider closes the stream. The status is `length`. The runner scores the part that came.
- The provider keeps the stream open and sends nothing. When the limit for one chunk is over, LangChain ends the stream with an error. The status is `error`, and the problem line says "No streaming chunk received for 120.0s" (the number is the limit). The runner scores the part that came, if there is a part. In one live run this came after 13,045 chunks. In another live run no chunk came at all (`chunks_received=0`). The limit was 120 seconds in both runs.

The progress lines show the characters of text and the characters of thinking. A model can think for minutes before the first text.

The limit for one chunk is 120 seconds at the thinking levels below `high`. At `high`, `xhigh` and `max` it is 900, 1800 and 7200 seconds, for a model that can think (`pi_agent_core/adapters/langchain_stream.py`; the runs above came before this rule). To set another limit, put `stream_chunk_timeout_seconds` in `[model]` of `agent.toml`, or set `LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S` to a number of seconds before you start the runner. The key wins over the variable, and the variable wins over the limit of the level. The value `0` turns the check off. The check is the `stream_chunk_timeout` of the `openai` provider of `langchain-openai` (version 1.4.3 in the test environment). A longer limit does not make a provider send what the provider does not send. A lower thinking level (`--thinking`) shortens most runs.

Check `thinking_format` in `agent.toml`. The value `gemini` makes the request carry the `thinking_config` of Google and no `reasoning_effort`. The first two live runs used it for a model that is not a Gemini model, and both streams ended early. In them the first token came after 62 and 68 seconds. After the setting was removed, the first token of the next run that finished came after 6 seconds. One run in between got no chunk in 120 seconds, so the setting is not the only cause of a stall.

## Modes

`model` mode measures the model. The model has no tools, no extensions, no skills and no compaction. The system prompt is "You are a helpful assistant." The run has two turns at most.

`agent` mode measures the model and the agent together. The runner starts the agent of the CLI with its tools. The agent works in a new empty folder in the temporary folder of the system. The name of the folder starts with `run-` and says nothing about the benchmark. The runner deletes the folder after the run. The project is not trusted.

The agent runs its tools with no question asked (`always-approve`). It stops after 40 turns, or after the `max_turns` of `agent.toml` when that file sets it. The runner takes the SVG from the last answer. If that answer has no whole SVG, it takes one from an earlier answer, and then from the newest `.svg` file in the folder. A whole picture is better than a cut picture.

> **CAUTION:** In `agent` mode the agent has all the tools and extensions of its installation. A tool can change files outside the run folder. The tools can include `web_search` and `fetch_url`, so the run is not offline. Use a model that you trust.

## The hidden pictures

The hidden pictures are your own files. They are not in the repository. They have two uses. They show whether the rubric is right (a good picture must score high). They also give a comparison for the picture of the model.

The runner keeps them away from the model in these ways:

- The runner makes a list of names from the paths. It opens no file.
- While the model works, the runner removes every variable that starts with `PELICAN_COMPLEX_` from the environment. It also removes `PI_USE_MOCK`. It puts them back at the end. A `local.env` file cannot bring them back.
- After the run, the runner looks for contact. It reads the text of every tool call and every tool result. Contact is one of these names: a hidden file, the folder of a hidden file, or a file of the benchmark (its code, its tests, this page, its report folders). A Windows path and its WSL form (`/mnt/c/...`) count as the same name.
- The runner checks that the picture is not a copy. A copy has 5 windows of 120 characters that are also in a hidden picture. The windows overlap. A new layout or other quotes do not hide a copy.

A run with contact or a copy is **void**. The report shows the score that the run would have, marks it void, and the exit code is 3. A void score does not count.

> **Note:** This is a check. It is not a sandbox. In `agent` mode the agent has your user rights, and it can read any file that you can read. A command can find and read a hidden picture with no name in the call and no name in the output. The check does not find this case. The check of copies finds it only when the picture holds long pieces of the file. Keep the hidden pictures in a folder that no tool of the agent has a reason to open.

## The score

The score is a percent of 103 points in 42 checks. A check gives a credit from 0 to 1. The points of a check are the credit times the weight.

| Group | Checks | Points | Check ids |
| :--- | ---: | ---: | :--- |
| `validity` | 5 | 14 | `svg.document`, `svg.well_formed`, `svg.standalone`, `svg.references`, `svg.no_cycles` |
| `detail` | 3 | 10 | `detail.shapes`, `detail.labels`, `detail.palette` |
| `candy` | 7 | 19 | `candy.flight`, `candy.bubble`, `candy.table`, `candy.board`, `candy.board_position`, `candy.consistency`, `candy.no_variable` |
| `puzzles` | 27 | 60 | `puzzle.cards`, `puzzle.stamps`, `puzzle.bar`, `puzzle.lock`, `puzzle.ball`, `puzzle.machines`, `puzzle.lily`, `puzzle.compare`, `puzzle.strawberry`, `puzzle.bell`, `puzzle.clock`, `puzzle.rank`, `puzzle.children`, `puzzle.scale`, `puzzle.monty`, `puzzle.birthday`, `puzzle.hanoi`, `puzzle.river`, `puzzle.snail`, `puzzle.cats`, `puzzle.boxes`, `puzzle.stroop`, `puzzle.equal_length`, `puzzle.syllogism`, `puzzle.percent`, `puzzle.palindrome`, `puzzle.sleeves` |

The `detail` group gives full credit at 500 shapes, 80 texts and 60 colors. Run `--score` on a saved answer to see the title, the weight and the evidence of each check.

How the rubric reads an answer:

- The rubric reads the **source** of the SVG. It does not draw the picture. A picture that scores high can look bad. A good picture with an odd structure can score low.
- The answer key is in `key.py`. A small solver computes each answer. The solver reads the candy table from the prompt. A test pins the final values.
- A text can support one answer only. Many answers are the same small number, and one text must not earn credit twice.
- A bare small number counts only next to a text that the prompt also asks for. A number with its unit counts in any place.
- A text that is hidden, outside the picture, or too small to read does not count.
- The reader accepts an SVG that is not strict XML (for example, a raw `<` in a text). A strict reader would turn the whole picture down. The check `svg.well_formed` takes points away for it.
- The reader cuts the largest whole SVG out of the reply. The reply can have text, code fences, or more than one SVG.
- The river plan (`puzzle.river`): a step starts at a marker (a circled number, "step 3") or ends at an arrow. One text can hold the whole plan. A text that has an arrow but names nothing of the puzzle is not a step.

## The comparison

The runner scores each hidden picture with the same rubric. The report then shows:

- the score of each hidden picture, and its size (shapes, texts, colors and characters);
- the score of the picture as a part of the mean score of the hidden pictures (1.00 means equal);
- the size of the picture as a part of the mean size of the hidden pictures;
- the checks in which the picture has less credit than the best hidden picture, the largest loss first.

A hidden picture that scores less than 90 percent gets a note with the checks that it lost. Then the rubric or the picture is wrong. Look at both.

The report never shows the name, the path or the text of a hidden picture. It names each picture `reference-1`, `reference-2` and so on. Each name has a 12-character digest, so you can tell which file it was.

## The report

The runner prints the report and writes files to a folder. The default folder is `<home>/benchmarks/pelican-complex/<UTC time>-<mode>/`. The home is not in a project.

| File | Content |
| :--- | :--- |
| `report.json` | All the data: status, tokens, times, every check with its expected answer, comparison, contact, problems. |
| `REPORT.md` | A short form with a table of the checks that lost points. |
| `reply.txt` | The answer of the model. |
| `candidate.svg` | The SVG that the runner scored. The runner does not write it when there is no SVG. |

The files use UTF-8 and LF line ends. The status `length` means that the answer is cut: the model reached its limit, the provider closed the stream, or the SVG has no closing tag. The runner scores what the model wrote. A stream that ends early has no token count, and the report then says "tokens not reported".

> **Note:** `report.json` holds the expected answer of every check. The console shows it for each check that lost points. Do not give a report to the model.

## Status

Tested: the key, the SVG reader, every check of the rubric, the hidden-picture rules, the settings, the report, the command line, and full runs in both modes. The tests use a scripted model and made-up pictures. They need no network and no key. In `agent` mode they use the real tools of the agent.

The tests of this benchmark passed on Windows 10 (Python 3.12) and in WSL (Linux, Python 3.12). CI runs Linux only.

Four live runs were made, on Windows, in `model` mode. The model is not a Gemini model, and it is behind a gateway that speaks the OpenAI protocol.

- 2026-12-07, thinking level `max`, with `thinking_format = "gemini"` in `agent.toml`: the provider closed the stream after about 48,000 characters, so the picture was cut. The report said 77.1 of 100. The run showed a fault in the reading of the river plan: a legal plan in one text got no credit. The fault is fixed and has tests. The same answer now scores 80.1, and the two hidden pictures score 100.0 each.
- 2026-12-07, thinking level `medium`, with the same setting: the first token came after 62 seconds, and no text came. After 309 seconds LangChain ended the stream, because no chunk had come for 120 seconds. The run had no answer, and the score was 0.0. The run showed three faults in the output: the progress line did not show the thinking, the status line said "first text" for the first token of thinking, and a run with no SVG printed 42 lines of checks above its one problem. The three faults are fixed and have tests.
- 2026-12-08, thinking level `medium`, with the setting removed: no chunk came in 120 seconds, so LangChain ended the stream after 131 seconds. The run had no SVG.
- 2026-12-08, thinking level `medium`, with the setting removed: the run finished after 170 seconds. The first token came after 6 seconds. The picture is complete (50,738 characters), and it scores 95.1 of 100 (97.9 of 103 points). The two hidden pictures score 100.0 each. Three checks have less than full credit: `detail.shapes` (364 shapes, 500 needed), `puzzle.machines` and `puzzle.bell`. For the last two, the picture has the right number (a "5" on the screwdriver, a "3" on the bell), but the rubric gives no credit: the "5" has no unit, and the "3" is too far from the word "strawberry". The rubric is strict here on purpose (see "The score").

Not verified: macOS. The runs above are four runs of one model through one gateway, so they show how the benchmark behaves, not how a model ranks.

## Change the prompt, the key or the rubric

- A test pins the SHA-256 of the prompt (`packages/pi-agent-cli/tests/test_pelican_complex_key.py`). When you change `prompt.txt`, change the pin on purpose. Then check that the solvers in `key.py` still give the right answers.
- The tests are the contract of the rubric. Do not make a test weaker to make it pass.
- A new check needs a part in the made-up picture (`packages/pi-agent-cli/tests/_pelican_complex_golden.py`). It also needs a test that removes the part and sees the score fall.
