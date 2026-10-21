import type { PluggableList } from "unified";
import rehypeKatex from "rehype-katex";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";

export const markdownRemarkPlugins: PluggableList = [remarkGfm, remarkMath];
export const markdownRehypePlugins: PluggableList = [rehypeKatex];

// Render math through the Markdown AST so streaming updates keep ownership
// of the DOM. Avoid applying KaTeX auto-render to an already mounted tree.
export function prepareMarkdownMath(source: string): string {
  return escapeUnclosedMathFlow(rewriteOutsideCode(source));
}

function rewriteOutsideCode(source: string): string {
  const parts: string[] = [];
  let index = 0;
  let proseStart = 0;

  while (index < source.length) {
    const lineEnd = source.indexOf("\n", index);
    const next = lineEnd === -1 ? source.length : lineEnd;
    const opening = fenceOpen(source.slice(index, next));
    if (!opening) {
      index = lineEnd === -1 ? source.length : lineEnd + 1;
      continue;
    }

    parts.push(rewriteProse(source.slice(proseStart, index)));
    const fenceEnd = consumeFence(source, index, opening);
    parts.push(source.slice(index, fenceEnd));
    index = fenceEnd;
    proseStart = fenceEnd;
  }

  parts.push(rewriteProse(source.slice(proseStart)));
  return parts.join("");
}

function consumeFence(source: string, start: number, fence: Fence): number {
  const firstBreak = source.indexOf("\n", start);
  if (firstBreak === -1) {
    return source.length;
  }

  let index = firstBreak + 1;
  while (index <= source.length) {
    const lineEnd = source.indexOf("\n", index);
    const next = lineEnd === -1 ? source.length : lineEnd;
    if (isFenceClose(source.slice(index, next), fence)) {
      return lineEnd === -1 ? source.length : lineEnd + 1;
    }
    if (lineEnd === -1) {
      return source.length;
    }
    index = lineEnd + 1;
  }

  return source.length;
}

function rewriteProse(text: string): string {
  let result = "";
  let index = 0;

  while (index < text.length) {
    if (text[index] !== "`") {
      const nextTick = text.indexOf("`", index);
      const end = nextTick === -1 ? text.length : nextTick;
      result += rewriteBrackets(text.slice(index, end));
      index = end;
      continue;
    }

    const start = index;
    let ticks = 0;
    while (index < text.length && text[index] === "`") {
      ticks += 1;
      index += 1;
    }
    const closer = "`".repeat(ticks);
    const end = text.indexOf(closer, index);
    if (end === -1) {
      result += rewriteBrackets(text.slice(start));
      break;
    }
    result += text.slice(start, end + ticks);
    index = end + ticks;
  }

  return result;
}

function rewriteBrackets(text: string): string {
  return text
    .replace(
      /\\\[([\s\S]*?)\\\]/g,
      (_match, body: string) => `\n$$\n${body.trim()}\n$$\n`,
    )
    .replace(/\\\(([\s\S]*?)\\\)/g, (_match, body: string) => `$${body}$`);
}

type Fence = {
  char: string;
  size: number;
};

function fenceOpen(line: string): Fence | null {
  const match = /^( {0,3})(`{3,}|~{3,})(.*)$/.exec(line);
  if (!match) {
    return null;
  }
  return { char: match[2][0], size: match[2].length };
}

function isFenceClose(line: string, fence: Fence): boolean {
  const match = /^( {0,3})(`{3,}|~{3,})[ \t]*$/.exec(line);
  return (
    match !== null &&
    match[2][0] === fence.char &&
    match[2].length >= fence.size
  );
}

// An opening `$$` with no closer makes remark-math treat every following line
// as display math. Streaming responses hit that state on every incomplete
// formula, so the opener is escaped until the closing fence arrives.
function escapeUnclosedMathFlow(source: string): string {
  const lines = source.split("\n");
  let fence: Fence | null = null;
  let openAt: number | null = null;
  let openSize = 0;

  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    if (fence) {
      if (isFenceClose(line, fence)) {
        fence = null;
      }
      continue;
    }
    if (openAt !== null) {
      const closeSize = mathFlowCloserSize(line);
      if (closeSize !== null && closeSize >= openSize) {
        openAt = null;
        openSize = 0;
      }
      continue;
    }
    const opening = fenceOpen(line);
    if (opening) {
      fence = opening;
      continue;
    }
    const openerSize = mathFlowOpenerSize(line);
    if (openerSize !== null) {
      openAt = index;
      openSize = openerSize;
    }
  }

  if (openAt === null) {
    return source;
  }
  lines[openAt] = escapeMathFlowOpener(lines[openAt]);
  return lines.join("\n");
}

function mathFlowOpenerSize(line: string): number | null {
  const match = /^( {0,3})(\${2,})([^$]*)$/.exec(line);
  return match ? match[2].length : null;
}

function mathFlowCloserSize(line: string): number | null {
  const match = /^( {0,3})(\${2,})[ \t]*$/.exec(line);
  return match ? match[2].length : null;
}

function escapeMathFlowOpener(line: string): string {
  return line.replace(/^((?: {0,3})\$+)/, (dollars) =>
    dollars.replaceAll("$", "\\$"),
  );
}
