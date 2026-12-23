/**
 * Incremental Markdown for a streaming answer (item C of the Intelligent UI research).
 *
 * Before this file, each throttled draw parsed the whole answer again and built the DOM of the whole
 * answer again. A long answer then costs more CPU at each draw, and a text selection in the answer is
 * lost at each draw.
 *
 * `MarkdownStream` keeps the start of the answer that cannot change any more ("frozen" blocks). Each
 * update parses only the text after the frozen part. The caller keeps the DOM of the frozen blocks and
 * builds again only the DOM of the tail.
 *
 * When a block is frozen:
 * - It is not one of the last two top-level blocks. More text changes the last block (an open code fence,
 *   a paragraph that becomes a table or a setext heading). The last block can also join the block before
 *   it: in `1. a\n\n3` the `3` is a paragraph, but when `.` comes it is the next item of the list.
 * - A blank line comes before the block after it. A cut at such a line gives the same blocks when the
 *   two parts are parsed alone as when the whole text is parsed. markdown-it already put all lines that
 *   belong together (a loose list, an indented code block, a quote) into one top-level block.
 * - The text has no link reference definition (`[x]: url`, also one inside a quote or a list item). A
 *   definition applies to the whole text, also to a block before it. Each character is in the unfrozen
 *   part when it arrives, so the parse of that part sees each definition. From then on the stream parses
 *   the whole text at each update, as before, until the text is replaced. Text with a carriage
 *   return that is not before a line feed is parsed whole too: markdown-it counts such a return as a
 *   new line, and the line numbers would not match `split("\n")`.
 *
 * When the new text does not start with the frozen text (the text was replaced, not added to), the
 * stream starts again.
 *
 * The invariant (tested in test/markdown-stream.test.ts): after each `update(text)`, the frozen blocks
 * and then the tail blocks are equal to `parseMarkdown(text)`.
 */
import { parseLocatedBlocks, type Block } from "./markdown.js";

export interface StreamUpdate {
  /** True when the caller must remove all frozen nodes: nothing is kept from earlier updates. */
  reset: boolean;
  /** Blocks frozen by this update. They come after the blocks frozen earlier, and do not change. */
  frozen: Block[];
  /** The blocks after all frozen blocks. They can change at the next update. */
  tail: Block[];
}

const LONE_CARRIAGE_RETURN = /\r(?!\n)/;

export class MarkdownStream {
  private frozenSource = "";
  /** The text in which a link reference definition was seen. While new text starts with it, the stream parses the whole text. */
  private wholeSince: string | undefined;

  /** The number of characters of the text that are frozen. */
  get frozenLength(): number {
    return this.frozenSource.length;
  }

  update(text: string): StreamUpdate {
    if (this.wholeSince !== undefined && !text.startsWith(this.wholeSince)) this.wholeSince = undefined;
    let reset = false;
    if (!text.startsWith(this.frozenSource) || this.wholeSince !== undefined || LONE_CARRIAGE_RETURN.test(text)) {
      reset = this.frozenSource !== "";
      this.frozenSource = "";
    }
    const rest = text.slice(this.frozenSource.length);
    const parsed = parseLocatedBlocks(rest);
    if (parsed.hasReferences && this.frozenSource !== "") {
      // A definition arrived: the frozen blocks may use it. Parse the whole text from now on.
      this.wholeSince = text;
      this.frozenSource = "";
      return { reset: true, frozen: [], tail: parseLocatedBlocks(text).located.map((item) => item.block) };
    }
    const located = parsed.located;
    const blocks = located.map((item) => item.block);
    if (parsed.hasReferences) this.wholeSince ??= text;
    if (this.wholeSince !== undefined || LONE_CARRIAGE_RETURN.test(text)) return { reset, frozen: [], tail: blocks };

    const lines = rest.split("\n");
    let cut = 0;
    for (let j = located.length - 2; j >= 1; j--) {
      const item = located[j];
      const previous = located[j - 1];
      if (!item || !previous || item.startLine < 1 || previous.endLine < 0) continue;
      if (previous.endLine > item.startLine) continue;
      if ((lines[item.startLine - 1] ?? "x").trim() !== "") continue;
      cut = j;
      break;
    }
    if (cut === 0) return { reset, frozen: [], tail: blocks };

    const startLine = located[cut]?.startLine ?? 0;
    let offset = 0;
    for (let line = 0; line < startLine; line++) offset += (lines[line]?.length ?? 0) + 1;
    this.frozenSource += rest.slice(0, offset);
    return { reset, frozen: blocks.slice(0, cut), tail: blocks.slice(cut) };
  }
}
