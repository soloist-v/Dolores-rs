// Browser API port, shared verbatim with the native BiDi driver. Semantic
// interpretation, reference identity and validation belong to the Rust engine.
export function createDomPort() {
  const documentId = Array.from(crypto.getRandomValues(new Uint32Array(4)), x => x.toString(16)).join("");
  const ids = new WeakMap(), nodes = new Map();
  let next = 0;
  const failure = (code, message) => { throw Object.assign(new Error(message), { code }); };
  const clipText = (value, maximum) => {
    let end=Math.min(value.length,maximum);
    if (end>0 && end<value.length && value.charCodeAt(end-1)>=0xd800 && value.charCodeAt(end-1)<=0xdbff && value.charCodeAt(end)>=0xdc00 && value.charCodeAt(end)<=0xdfff) end--;
    const text=value.slice(0,end);
    // JSON/Rust transports require Unicode scalar values, including when page
    // scripts themselves created an unpaired UTF-16 surrogate.
    return text.toWellFormed ? text.toWellFormed() : text.replace(/[\uD800-\uDBFF][\uDC00-\uDFFF]|[\uD800-\uDFFF]/g, pair=>pair.length===2 ? pair : "\ufffd");
  };
  const remember = element => {
    let id = ids.get(element);
    if (!id) { id = String(++next); ids.set(element, id); nodes.set(id, new WeakRef(element)); }
    return id;
  };
  const query = (selector, root = document) => {
    const split = selector.indexOf(">>>");
    if (split >= 0) {
      const host = query(selector.slice(0, split).trim(), root);
      return host?.shadowRoot ? query(selector.slice(split + 3).trim(), host.shadowRoot) : null;
    }
    try {
      const found = root.querySelector(selector);
      if (found) return found;
      for (const host of root.querySelectorAll("*")) { if (host.shadowRoot) { const nested = query(selector, host.shadowRoot); if (nested) return nested; } }
    } catch (error) { failure("invalid_selector", error.message); }
    return null;
  };
  const queryAll = (selector, root = document) => {
    const split = selector.indexOf(">>>");
    if (split >= 0) return queryAll(selector.slice(0, split).trim(), root).flatMap(host => host.shadowRoot ? queryAll(selector.slice(split + 3).trim(), host.shadowRoot) : []);
    try {
      const result = Array.from(root.querySelectorAll(selector));
      for (const host of root.querySelectorAll("*")) if (host.shadowRoot) result.push(...queryAll(selector, host.shadowRoot));
      return result;
    } catch (error) { failure("invalid_selector", error.message); }
  };
  const isTextLocator = locator => locator && typeof locator === "object" && locator.by === "text";
  const resolve = locator => {
    let element;
    if (isTextLocator(locator)) {
      const matches = textMatches(locator, true);
      if (matches.length > 1) failure("ambiguous_locator", `Text matches ${matches.length} visible elements; query a narrower region and use its reference`);
      element = matches[0];
      if (!element) {
        const hidden = textMatches(locator, false);
        if (hidden.length > 1) failure("ambiguous_locator", "Text matches multiple hidden elements; use a CSS selector or reference");
        element = hidden[0];
      }
    } else element = locator.startsWith("node:") ? nodes.get(locator.slice(5))?.deref() : query(locator);
    if (!element?.isConnected) failure(typeof locator === "string" && locator.startsWith("node:") ? "stale_ref" : "not_found", "Element is unavailable; take a fresh snapshot or query");
    return element;
  };
  const visible = (element, blocked = new WeakMap()) => {
    // Cache ancestor suppression only within this observation, so opacity/inert/
    // aria-hidden on a shadow host also applies to its descendants.
    const pending=[];let at=element;
    while (at && !blocked.has(at)) {pending.push(at);at=at.parentElement ?? at.getRootNode()?.host;}
    let hidden=at ? blocked.get(at) : false;
    while (pending.length) {
      const node=pending.pop(), style=getComputedStyle(node);
      hidden ||= style.display === "none" || Number(style.opacity) === 0 || node.matches('[inert],[hidden],[aria-hidden="true"]');
      blocked.set(node,hidden);
    }
    const style=getComputedStyle(element), rect=element.getBoundingClientRect();
    return !blocked.get(element) && style.visibility !== "hidden" && style.visibility !== "collapse" && (style.display === "contents" || rect.width>0 && rect.height>0);
  };
  const normalizeText = text => text.replace(/\s+/g, " ").trim();
  const textMatches = (locator, visibleOnly) => {
    const normalize = text => { const value = normalizeText(text); return locator.caseSensitive ? value : value.toLowerCase(); };
    const needle = normalize(locator.text), result = [], blocked = new WeakMap();
    let count = 0, size = 0;
    const matches = text => locator.exact ? normalize(text) === needle : normalize(text).includes(needle);
    const visit = (element, depth) => {
      if (++count > 20000 || depth > 200) failure("locator_limit", "Text locator search exceeded its DOM budget; use a narrower CSS selector or reference");
      if (["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "HEAD"].includes(element.tagName)) return {text:"", matched:false};
      const shown = !visibleOnly || visible(element, blocked);
      let own = "", text = "", childMatch = false;
      const children = [...element.childNodes, ...(element.shadowRoot?.childNodes ?? [])];
      for (const child of children) {
        if (child.nodeType === 3 && shown) {
          const value = child.textContent ?? "";
          size += value.length;
          if (size > 4 * 1024 * 1024) failure("locator_limit", "Text locator search exceeded its text budget; use a CSS selector or reference");
          own += value; text += value;
        } else if (child.nodeType === 1) {
          const nested = visit(child, depth + 1);
          text += nested.text; childMatch ||= nested.matched;
        }
      }
      if (shown && element.tagName === "INPUT" && ["button", "submit", "reset"].includes(element.type)) own = text = element.value;
      const matched = shown && matches(text);
      // Retain the smallest matching element, and independently matching direct
      // text. A hidden duplicate must not mask visible ancestor text.
      if (matched && (!childMatch || matches(own))) result.push(element);
      return {text, matched:matched || childMatch};
    };
    if (document.documentElement) visit(document.documentElement, 0);
    return result;
  };
  const waitMatches = (locator, state) => {
    const visibleState = state === "visible" || state === "hidden";
    let matches;
    if (isTextLocator(locator)) matches = textMatches(locator, visibleState);
    else if (locator.startsWith("node:")) {
      const node = nodes.get(locator.slice(5))?.deref();
      matches = node?.isConnected ? [node] : [];
    } else matches = queryAll(locator);
    if (visibleState) matches = matches.filter(element => visible(element));
    return state === "hidden" || state === "detached" ? matches.length === 0 : matches.length > 0;
  };
  const state = locator => {
    const element = resolve(locator);
    element.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    const rect = element.getBoundingClientRect();
    const left = Math.max(0, rect.left), right = Math.min(innerWidth, rect.right);
    const top = Math.max(0, rect.top), bottom = Math.min(innerHeight, rect.bottom);
    const x = (left + right) / 2, y = (top + bottom) / 2;
    let hit = document.elementFromPoint(x, y);
    while (hit?.shadowRoot?.elementFromPoint) { const nested = hit.shadowRoot.elementFromPoint(x, y); if (!nested || nested === hit) break; hit = nested; }
    const owns = target => { while (target) { if (target === element || element.contains(target)) return true; target = target.getRootNode()?.host; } return false; };
    return { connected: element.isConnected, visible: visible(element) && right > left && bottom > top, enabled: !element.matches(":disabled") && element.getAttribute("aria-disabled") !== "true", hit: owns(hit), covering: hit ? `${hit.tagName.toLowerCase()}${hit.id ? "#" + hit.id : ""}` : "viewport", x, y };
  };
  // Collect facts only. Rust owns semantic interpretation, query and pagination.
  const collect = (operation = {}) => {
    if (operation.documentId && operation.documentId !== documentId) failure("stale_ref", "Document changed during observation; query the new document");
    const root = operation.scope || operation.locator ? resolve(operation.scope ?? operation.locator) : document.body ?? document.documentElement;
    const selected = operation.query?.by === "css" ? new Set() : undefined;
    const matches = element => {
      try {
        const selectors=operation.query.selector.split(">>>").map(s=>s.trim());let at=element;
        for (let i=selectors.length-1;i>=0;i--) {if (!at || !at.matches(selectors[i])) return false;if (i) at=at.getRootNode()?.host;}
        return true;
      }
      catch (error) { failure("invalid_selector", error.message); }
    };
    const result = [], stack = [{ element: root, depth: 0, parent: null }];
    let size = 0, truncated = false;
    const blocked=new WeakMap();
    while (stack.length && result.length < 20000) {
      const { element, depth, parent } = stack.pop();
      if (["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "HEAD"].includes(element.tagName)) continue;
      const id = remember(element);
      const attributes = Object.fromEntries(["id", "name", "type", "role", "href", "aria-label", "aria-labelledby", "aria-disabled", "aria-checked", "aria-expanded", "aria-selected", "aria-required", "required", "aria-level", "title", "placeholder", "alt", "tabindex", "contenteditable", "multiple", "rowspan", "colspan", "scope", "aria-rowcount", "aria-colcount", "aria-rowspan", "aria-colspan"].filter(name => element.hasAttribute(name)).map(name => [name, (() => { const value=element.getAttribute(name);if(value.length>2000) truncated=true;return clipText(value,2000); })()]));
      if (element.tagName === "A" && attributes.href) attributes.href = element.href;
      if (typeof element.selected === "boolean") attributes["aria-selected"] = String(element.selected);
      if (element.tagName === "DETAILS") attributes["aria-expanded"] = String(element.open);
      const labelled = attributes["aria-labelledby"]?.split(/\s+/).map(id => document.getElementById(id)?.textContent ?? "").join(" ");
      const label = labelled || Array.from(element.labels ?? [], label => label.textContent).join(" ");
      if (label.length>2000) truncated=true;
      const children = Array.from(element.shadowRoot?.childNodes ?? element.childNodes);
      const parts = [];
      for (const child of children) {
        if (child.nodeType === 3) {
          const text = child.textContent ?? "";
          if (text.length > 1000000) truncated = true;
          if (text) parts.push({ text: clipText(text,1000000) });
        } else if (child.nodeType === 1) parts.push({ child: remember(child) });
      }
      const text = children.filter(node => node.nodeType === 3).map(node => node.textContent).join(" ");
      const textPreview=clipText(text,2000);
      const node = { id, tag: element.tagName.toLowerCase(), depth, parent, parts, text: textPreview, label: clipText(label,2000), attributes,
        visible: visible(element,blocked),
        disabled: element.matches(":disabled") || attributes["aria-disabled"] === "true",
        value: typeof element.value === "string" && element.type !== "password" ? clipText(element.value,2000) : null,
        checked: typeof element.checked === "boolean" ? element.checked : null };
      size += JSON.stringify(node).length;
      if (size > 4 * 1024 * 1024) { truncated = true; break; }
      result.push(node);
      if (selected && matches(element)) selected.add(id);
      for (let i = children.length - 1; i >= 0; i--) if (children[i].nodeType === 1) stack.push({ element: children[i], depth: depth + 1, parent: id });
    }
    for (const [id, reference] of nodes) if (!reference.deref()?.isConnected) nodes.delete(id);
    let rawValue = null;
    if (operation.action === "read") {
      if (operation.format === "html") rawValue = root.outerHTML;
      if (operation.format === "attributes") rawValue = Object.fromEntries(Array.from(root.attributes, attr => [attr.name, attr.value]));
      if (operation.format === "value") rawValue = root.type === "password" ? "[redacted]" : root.value ?? root.textContent;
      if (typeof rawValue === "string" && rawValue.length > 1000000) { rawValue = clipText(rawValue,1000000); truncated = true; }
    }
    return { documentId, url: location.href, title: document.title, scope: operation.scope || operation.locator ? remember(root) : null,
      nodes: result, selection: selected ? [...selected] : null, rawValue, truncated: truncated || stack.length > 0 };
  };
  const events = element => {
    element.dispatchEvent(new InputEvent("input", { bubbles: true, composed: true, inputType: "insertText" }));
    element.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
  };
  const setValue = (element, text) => {
    if (element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement) {
      const prototype = element instanceof HTMLInputElement ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
      Object.getOwnPropertyDescriptor(prototype, "value").set.call(element, text);
    } else if (element.isContentEditable) element.textContent = text;
    else failure("not_editable", "Element is not an editable field");
    events(element);
  };
  const perform = (operation, chord, files) => {
    const { action, locator } = operation;
    const element = locator && action !== "wait" ? resolve(locator) : null;
    switch (action) {
      case "click":
        element.focus?.();
        if (operation.button !== "left") failure("unsupported", "This driver requires native input for non-left clicks");
        for (let i = 0; i < operation.count; i++) element.click();
        if (operation.count === 2) element.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
        return { inputMode: "dom" };
      case "fill": element.focus(); setValue(element, operation.text); return { inputMode: "dom" };
      case "type": {
        element.focus();
        if (typeof element.setRangeText === "function" && element.selectionStart !== null) { element.setRangeText(operation.text, element.selectionStart, element.selectionEnd, "end"); events(element); }
        else if (element.isContentEditable) { if (!document.execCommand("insertText", false, operation.text)) failure("not_editable", "Text insertion failed"); }
        else setValue(element, String(element.value ?? "") + operation.text);
        return { inputMode: "dom" };
      }
      case "press": {
        const target = element ?? document.activeElement;
        target.focus?.();
        const options = { key: chord.key, code: chord.code, bubbles: true, composed: true, cancelable: true, altKey: !!(chord.modifiers & 1), ctrlKey: !!(chord.modifiers & 2), metaKey: !!(chord.modifiers & 4), shiftKey: !!(chord.modifiers & 8) };
        const allowed = target.dispatchEvent(new KeyboardEvent("keydown", options));
        if (allowed && (chord.modifiers & 6) && chord.key.toLowerCase() === "a") target.select?.();
        else if (allowed && !chord.modifiers && chord.key === "Enter" && target.form) target.form.requestSubmit();
        else if (allowed && !chord.modifiers && chord.key.length === 1 && "value" in target) { const start = target.selectionStart ?? target.value.length, end = target.selectionEnd ?? start; setValue(target, target.value.slice(0, start) + chord.key + target.value.slice(end)); }
        target.dispatchEvent(new KeyboardEvent("keyup", options));
        return { inputMode: "dom", defaultBrowserBehavior: false };
      }
      case "focus": { element.focus(); let active = document.activeElement; while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement; return { focused: active === element }; }
      case "hover": for (const name of ["mouseover", "mouseenter", "mousemove"]) element.dispatchEvent(new MouseEvent(name, { bubbles: true })); return { inputMode: "dom" };
      case "check":
        if (!(element instanceof HTMLInputElement) || !["checkbox", "radio"].includes(element.type)) failure("not_checkable", "Element is not a checkbox or radio");
        if (element.checked !== operation.checked) element.click();
        if (element.checked !== operation.checked) failure("state_mismatch", "The requested checked state was not reached");
        return { checked: element.checked, inputMode: "dom" };
      case "select": {
        if (!(element instanceof HTMLSelectElement)) failure("not_selectable", "Element is not a select");
        const wanted = new Set(operation.values), available = new Set(Array.from(element.options, option => option.value));
        if ([...wanted].some(value => !available.has(value)) || (!element.multiple && wanted.size > 1)) failure("invalid_option", "Option values do not match the select");
        for (const option of element.options) option.selected = wanted.has(option.value);
        events(element); return { values: Array.from(element.selectedOptions, option => option.value) };
      }
      case "scroll": (element ?? window).scrollBy({ left: operation.x, top: operation.y, behavior: "instant" }); return { scrolled: true };
      case "drag": {
        const source = resolve(operation.source), destination = resolve(operation.destination), dataTransfer = new DataTransfer();
        for (const [target, name] of [[source, "dragstart"], [destination, "dragenter"], [destination, "dragover"], [destination, "drop"], [source, "dragend"]]) target.dispatchEvent(new DragEvent(name, { bubbles: true, cancelable: true, dataTransfer }));
        return { inputMode: "dom" };
      }
      case "wait": {
        let matched = true;
        if (operation.locator) matched = waitMatches(operation.locator, operation.state);
        if (operation.text) matched &&= waitMatches({by:"text",text:operation.text,exact:false,caseSensitive:false}, operation.state);
        return { matched };
      }
      case "storage": {
        const storage = operation.area === "session" ? sessionStorage : localStorage;
        switch (operation.mode) {
          case "list": return { entries: Object.fromEntries(Array.from({ length: storage.length }, (_, i) => { const key = storage.key(i); return [key, storage.getItem(key)]; })) };
          case "get": if (!operation.key) failure("invalid_params", "key is required"); return { value: storage.getItem(operation.key) };
          case "set": if (!operation.key || operation.value == null) failure("invalid_params", "key and value are required"); storage.setItem(operation.key, operation.value); break;
          case "remove": if (!operation.key) failure("invalid_params", "key is required"); storage.removeItem(operation.key); break;
          case "clear": storage.clear(); break;
        }
        return { updated: true };
      }
      case "upload": {
        if (!(element instanceof HTMLInputElement) || element.type !== "file") failure("not_file_input", "Element is not a file input");
        if (!files?.length || (!element.multiple && files.length > 1)) failure("invalid_params", "File count does not match the input");
        const transfer = new DataTransfer();
        for (const file of files) { const binary = atob(file.data), bytes = Uint8Array.from(binary, char => char.charCodeAt(0)); transfer.items.add(new File([bytes], file.name)); }
        element.files = transfer.files; events(element);
        return { files: transfer.files.length, inputMode: "dom" };
      }
      default: failure("unsupported", `DOM port cannot execute ${action}`);
    }
  };
  return { documentId, identity: () => documentId, element: resolve, collect, state, perform };
}
