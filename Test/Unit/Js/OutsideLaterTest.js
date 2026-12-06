/**
 * Standalone check of view/frontend/web/js/outside-later.js (plain node, no packages, no browser):
 * the script runs in a vm context with a stand-in window, document and script element.
 *   node app/code/Storeframe/Rustpack/Test/Unit/Js/OutsideLaterTest.js
 * Exit code 0 when every case passes, 1 otherwise.
 */
'use strict';
const fs = require('fs'), path = require('path'), vm = require('vm');
const source = fs.readFileSync(path.join(__dirname, '../../../view/frontend/web/js/outside-later.js'), 'utf8');

let checks = 0, failures = 0;
function check(name, expected, actual) {
    checks++;
    const e = JSON.stringify(expected), a = JSON.stringify(actual);
    if (e !== a) {
        failures++;
        console.error('FAIL ' + name + '\n  expected ' + e + '\n  actual   ' + a);
    }
}

const OUT = 'https://other.test/widget.js', OWN = 'https://shop.test/static/a.js';

/** A page with the script loaded. `started` lists the addresses the browser was really given. */
function page(options) {
    options = options || {};
    const p = { started: [], listeners: {}, timers: [], appended: [] };
    class Element {
        constructor() { this.attrs = {}; this.attributes = []; this.listeners = {}; }
        setAttribute(n, v) {
            this.attrs[n] = String(v);
            this.attributes = Object.keys(this.attrs).map(k => ({ name: k, value: this.attrs[k] }));
        }
        getAttribute(n) { return Object.prototype.hasOwnProperty.call(this.attrs, n) ? this.attrs[n] : null; }
        hasAttribute(n) { return Object.prototype.hasOwnProperty.call(this.attrs, n); }
        addEventListener(n, f) { this.listeners[n] = f; }
        appendChild(c) { p.appended.push(c); c.parentNode = this; return c; }
        removeChild(c) { c.parentNode = null; c.removed = true; return c; }
    }
    class HTMLScriptElement extends Element {
        constructor() { super(); this.nodeName = 'SCRIPT'; this.async = true; this.real = ''; }
    }
    Object.defineProperty(HTMLScriptElement.prototype, 'src', {
        configurable: true, enumerable: true,
        get() { return this.real; },
        set(v) { this.real = String(v); p.started.push(this.real); }
    });
    const head = new Element();
    head.isConnected = true;
    const window = {
        Element, HTMLScriptElement,
        location: { host: 'shop.test' },
        addEventListener(n, f) { p.listeners[n] = f; },
        removeEventListener(n) { delete p.listeners[n]; },
        setTimeout(f, ms) { p.timers.push({ f, ms }); }
    };
    window.top = options.framed ? {} : window;
    const document = {
        baseURI: 'https://shop.test/page.html', head, documentElement: head,
        createElement() { return new HTMLScriptElement(); }
    };
    class MutationObserver {
        constructor(f) { p.observe = f; }
        observe() {}
        disconnect() { p.disconnected = true; }
    }
    vm.runInNewContext(source, { window, document, URL, WeakMap, MutationObserver });
    p.script = () => new HTMLScriptElement();
    p.head = head;
    /** Runs every waiting timer, also those added meanwhile. */
    p.run = () => { while (p.timers.length) { p.timers.shift().f(); } };
    /** A script written in the page, as the parser adds it. */
    p.parse = (attrs) => {
        const node = new HTMLScriptElement();
        node.attrs = Object.assign({}, attrs);
        node.attributes = Object.keys(attrs).map(k => ({ name: k, value: attrs[k] }));
        node.parentNode = head;
        p.observe([{ addedNodes: [node] }]);
        return node;
    };
    return p;
}

// created by script, other host: waits, and reads back its address
let p = page(), s = p.script();
s.src = OUT;
check('outside script waits', [], p.started);
check('held address reads back', OUT, s.src);

// own host, RequireJS, ordered, module: start at once
const own = p.script(); own.src = OWN;
const req = p.script(); req.setAttribute('data-requiremodule', 'x'); req.src = OUT + '?r';
const ordered = p.script(); ordered.async = false; ordered.src = OUT + '?o';
const mod = p.script(); mod.setAttribute('type', 'module'); mod.src = OUT + '?m';
const viaAttr = p.script(); viaAttr.setAttribute('src', OUT + '?a');
check('own, requirejs, ordered and module start at once', [OWN, OUT + '?r', OUT + '?o', OUT + '?m'], p.started);

// first input: held ones start in the order they were asked for, one per task
p.started.length = 0;
p.listeners.keydown();
check('nothing starts inside the input handler', [], p.started);
check('listeners removed after the first input', undefined, p.listeners.scroll);
p.run();
check('held scripts start in order', [OUT, OUT + '?a'], p.started);
const late = p.script(); late.src = OUT + '?late';
check('after release an outside script starts at once', OUT + '?late', p.started[2]);

// no input: starts 5 seconds after load
p = page(); s = p.script(); s.src = OUT;
p.listeners.load();
check('timer set at load', 5000, p.timers[0].ms);
p.run();
check('timer starts the held script', [OUT], p.started);

// written in the page with async: taken out, a copy with the same attributes starts later
p = page();
let node = p.parse({ src: OUT, async: '', id: 'w', 'data-key': 'k' });
check('written async script is taken out', ['javascript/later', true], [node.getAttribute('type'), node.removed]);
p.listeners.pointerdown(); p.run();
check('its copy starts later', [OUT], p.started);
check('copy keeps attributes and place', ['w', 'k', true], [p.appended[0].getAttribute('id'),
    p.appended[0].getAttribute('data-key'), p.appended[0].parentNode === p.head]);

// written in the page without async, or on the own host: left alone
node = page().parse({ src: OUT });
check('written script without async is left alone', [null, undefined], [node.getAttribute('type'), node.removed]);
node = page().parse({ src: OWN, async: '' });
check('written own script is left alone', undefined, node.removed);

// inside a frame the script does nothing
p = page({ framed: true }); s = p.script(); s.src = OUT;
check('framed page: normal loading', [OUT], p.started);

console.log((checks - failures) + ' of ' + checks + ' checks passed');
process.exit(failures ? 1 : 0);
