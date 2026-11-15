// Each browser supports promises for these APIs. Firefox uses its native browser
// namespace, Chromium uses chrome. No Node runtime or extension polyfill is needed.
declare global { var chrome: any; var browser: any; }
export const api = globalThis.browser ?? globalThis.chrome;
