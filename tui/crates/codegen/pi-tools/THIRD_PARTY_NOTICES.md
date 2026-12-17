# Third-Party Notices

This crate contains code ported from, or derived from, the open-source
projects listed under [Ported source code](#ported-source-code). The
original license terms are reproduced below, as required by those licenses.

Ported files have been modified from their originals (translated between
languages, adapted to this crate's `Tool` trait and runtime, and extended);
this file constitutes the prominent notice of those changes required by
Apache License 2.0 §4(b).

## Ported source code

### openai/codex

The tool implementations under `src/implementations/codex/` (`apply_patch`,
`grep_files`, `list_dir`, `read_file`) are ported from the
[openai/codex](https://github.com/openai/codex) project
(`codex-rs/core/src/tools/handlers/`).

Copyright 2025 OpenAI

Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

    http://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.

### sst/opencode

The tool implementations under `src/implementations/opencode/` (`bash`,
`edit`, `glob`, `grep`, `read`, `skill`, `todowrite`, `write`) are ported
from the [sst/opencode](https://github.com/sst/opencode) project
(`packages/opencode/src/tool/`).

MIT License

Copyright (c) 2025 opencode

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
