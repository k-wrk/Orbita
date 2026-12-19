// Run by tests/js_runtime.rs: `node runtime_patch.mjs assets/ob_runtime.js`.
import fs from "node:fs";
// A small DOM, enough for the runtime: nodes with childNodes, attributes, styles, listeners.
class N { constructor() { this.parentNode = null; } }
class T extends N { constructor(d) { super(); this.data = d; this.nodeType = 3; } }
class E extends N {
  constructor(tag) { super(); this.tag = tag; this.nodeType = 1; this.attrs = {}; this.value = ""; this.childNodes = []; this.listeners = {};
    this.style = { _p: {}, setProperty(k, v) { this._p[k] = v; }, removeProperty(k) { delete this._p[k]; } }; }
  setAttribute(k, v) { this.attrs[k] = v; } removeAttribute(k) { delete this.attrs[k]; }
  addEventListener(n, f) { (this.listeners[n] ||= []).push(f); }
  fire(n, e) { (this.listeners[n] || []).forEach((f) => f(e)); }
  _adopt(c) { if (c.parentNode) c.parentNode.removeChild(c); c.parentNode = this; }
  appendChild(c) { if (c.isFrag) { for (const k of [...c.childNodes]) this.appendChild(k); return c; } this._adopt(c); this.childNodes.push(c); return c; }
  insertBefore(c, ref) { this._adopt(c); const i = ref ? this.childNodes.indexOf(ref) : this.childNodes.length; this.childNodes.splice(i, 0, c); return c; }
  removeChild(c) { const i = this.childNodes.indexOf(c); if (i >= 0) this.childNodes.splice(i, 1); c.parentNode = null; return c; }
  replaceChild(n, o) { const i = this.childNodes.indexOf(o); this._adopt(n); this.childNodes.splice(i, 1, n); o.parentNode = null; }
  replaceChildren(...c) { this.childNodes.forEach((k) => (k.parentNode = null)); this.childNodes = []; c.forEach((k) => this.appendChild(k)); }
  contains() { return false; } querySelector() { return null; }
}
globalThis.document = { createElement: (t) => new E(t), createTextNode: (d) => new T(String(d)),
  createDocumentFragment: () => Object.assign(new E("#frag"), { isFrag: true }), activeElement: null };
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
const copy = path.join(os.tmpdir(), `ob_runtime_${process.pid}.mjs`);
fs.copyFileSync(process.argv[2], copy);
const { mount, ob_jsx: h, useState } = await import(pathToFileURL(copy).href);
fs.rmSync(copy, { force: true });
const tick = () => new Promise((r) => setTimeout(r, 5));
const ok = (c, m) => { if (!c) { console.error("FAIL", m); process.exitCode = 1; } else console.log("ok  ", m); };

// 1. a counter: the same button element survives, its text changes, the handler sees new state
let bump;
const Counter = () => {
  const [n, set] = useState(0);
  bump = () => set(n + 1);
  return h("div", { class: "c" + n }, [h("button", { onClick: () => set(n + 1) }, ["n=", n]), n > 1 ? h("p", {}, ["big"]) : null]);
};
const root = new E("section");
mount(Counter, root);
const btn = root.childNodes[0].childNodes[0];
btn.fire("click"); await tick();
ok(root.childNodes[0].childNodes[0] === btn, "button element is the same after a redraw");
ok(btn.childNodes[1].data === "1", "text updated in place");
ok(root.childNodes[0].attrs.class === "c1", "attribute updated");
btn.fire("click"); await tick();
ok(root.childNodes[0].childNodes[1]?.tag === "p", "new element appended");
ok(btn.listeners.click.length === 1, "one listener, handler swapped");

// 2. input keeps identity and focus-relevant state
const Form = () => { const [t, set] = useState("a"); return h("form", {}, [h("input", { value: t, onInput: () => set(t + "b") })]); };
const r2 = new E("div"); mount(Form, r2);
const input = r2.childNodes[0].childNodes[0]; input.fire("input"); await tick();
ok(r2.childNodes[0].childNodes[0] === input && input.value === "ab", "input element survives with its value");

// 3. keyed list reorder keeps the element of each key
let setItems;
const List = () => { const [items, s] = useState(["a", "b", "c"]); setItems = s; return h("ul", {}, items.map((k) => h("li", { key: k }, [k]))); };
const r3 = new E("div"); mount(List, r3);
const ul = r3.childNodes[0]; const [la, lb, lc] = ul.childNodes;
setItems(["c", "a", "d"]); await tick();
ok(ul.childNodes[0] === lc && ul.childNodes[1] === la && ul.childNodes.length === 3, "keyed items move, not rebuild");
ok(!ul.childNodes.includes(lb) && ul.childNodes[2].childNodes[0].data === "d", "removed key gone, new key created");

// 4. a different tag is replaced, style table is patched
let flip;
const Swap = () => { const [f, s] = useState(false); flip = s; return h("div", { style: { color: f ? "red" : "blue", "--p": 1 } }, [f ? h("em", {}, ["x"]) : h("b", {}, ["x"])]); };
const r4 = new E("div"); mount(Swap, r4); const d4 = r4.childNodes[0];
flip(true); await tick();
ok(r4.childNodes[0] === d4 && d4.childNodes[0].tag === "em", "tag change replaces only that node");
ok(d4.style.color === "red" && d4.style._p["--p"] === "1", "style properties patched");
