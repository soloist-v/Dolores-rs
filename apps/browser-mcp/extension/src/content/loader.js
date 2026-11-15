// Content script entrypoints are classic scripts; load packaged ES modules.
void import((globalThis.browser ?? globalThis.chrome).runtime.getURL("content/index.js"));
