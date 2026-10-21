import assert from "node:assert/strict";
import { markdownUrl } from "../lib/markdownUrl.ts";
import test from "node:test";
import { createParser } from "svelte-exmarkdown/utils";
import {
  markdownRehypePlugins,
  markdownRemarkPlugins,
  prepareMarkdownMath,
} from "./markdownMath.ts";

const parse = createParser([
  ...markdownRemarkPlugins.map(remarkPlugin => ({ remarkPlugin })),
  ...markdownRehypePlugins.map(rehypePlugin => ({ rehypePlugin })),
]);
function inspectMarkdown(source) {
  const classes = [], text = [];
  function visit(node) {
    if (node.properties?.class) classes.push(...node.properties.class.split(" "));
    if (node.type === "text") text.push(node.value);
    node.children?.forEach(visit);
  }
  visit(parse(prepareMarkdownMath(source)));
  return { classes, text: text.join("") };
}

test("inline and display math produce KaTeX nodes in the Svelte parser", () => {
  const result = inspectMarkdown("Energy $E=mc^2$ today\n\n$$\nx^2\n$$");
  assert.ok(result.classes.includes("katex"));
  assert.ok(result.classes.includes("katex-display"));
  assert.match(result.text, /today/);
});

test("latex bracket delimiters produce math nodes", () => {
  const result = inspectMarkdown("Inline \\(a+b\\) and\n\\[\nc^2\n\\]");
  assert.ok(result.classes.includes("katex"));
  assert.ok(result.classes.includes("katex-display"));
  assert.match(result.text, /Inline/);
});

test("an incomplete display formula does not swallow the rest of the message", () => {
  const result = inspectMarkdown("See\n\n$$\nx^2\n\nStill visible");
  assert.match(result.text, /Still visible/);
  assert.ok(!result.classes.includes("katex"));
});

test("math delimiters inside code stay literal", () => {
  const result = inspectMarkdown("```\n\\[x\\]\n$$\ny\n$$\n```\n\n`$E=mc^2$`");
  assert.ok(!result.classes.includes("katex"));
  assert.match(result.text, /\\\[x\\\]/);
  assert.match(result.text, /\$E=mc\^2\$/);
});

test("Markdown keeps safe URLs and filters executable schemes", () => {
  for (const value of ["https://example.test", "mailto:hello@example.test", "../file.md", "#section"]) assert.equal(markdownUrl(value), value);
  for (const value of ["javascript:alert(1)", "java\tscript:alert(1)", "data:text/html,<script></script>", "vbscript:msgbox(1)"]) assert.equal(markdownUrl(value), undefined);
});
