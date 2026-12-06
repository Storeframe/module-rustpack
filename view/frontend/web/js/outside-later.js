/**
 * Printed inline as the first script of a storefront page while `rustpack/storefront/outside_later`
 * is on (Plugin/OutsideLater.php). Scripts from another host that nothing waits for in order start
 * after the first input of the visitor, or WAIT ms after the page has loaded, one per task.
 * Decided by address and by how the script is loaded only:
 *  - held: a classic script whose address is on another host and that is loaded without order,
 *    either created by script or written in the page with `async`;
 *  - left alone: the shop's own host, a script RequireJS loads (`data-requiremodule`), a script
 *    with `async` switched off, a module script, a script written in the page without `async`.
 * A browser without what this needs runs every script the normal way.
 */
(function (window, document) {
    'use strict';
    var WAIT = 5000,
        INPUTS = ['pointerdown', 'touchstart', 'keydown', 'wheel', 'scroll', 'mousemove'],
        proto = window.HTMLScriptElement && window.HTMLScriptElement.prototype,
        src = proto && Object.getOwnPropertyDescriptor(proto, 'src'),
        setAttribute = window.Element && window.Element.prototype.setAttribute,
        own = window.location.host,
        held = typeof WeakMap === 'function' ? new WeakMap() : null,
        queue = [],
        open = false,
        observer;

    if (window.top !== window || !src || !src.set || !src.configurable || !setAttribute || !held ||
        typeof URL !== 'function' || typeof MutationObserver !== 'function') {
        return;
    }

    function outside(address) {
        var url;

        try {
            url = new URL(String(address), document.baseURI);
        } catch (e) {
            return false;
        }
        return (url.protocol === 'http:' || url.protocol === 'https:') && url.host !== own;
    }

    function classic(node) {
        var type = String(node.getAttribute('type') || '').toLowerCase();

        return type === '' || type === 'text/javascript' || type === 'application/javascript';
    }

    function waits(node, address) {
        return !open && !held.has(node) && node.async !== false && classic(node) &&
            !node.hasAttribute('data-requiremodule') && outside(address);
    }

    Object.defineProperty(proto, 'src', {
        configurable: true,
        enumerable: src.enumerable,
        get: function () {
            var entry = held.get(this);

            return entry ? entry.address : src.get.call(this);
        },
        set: function (value) {
            if (waits(this, value)) {
                held.set(this, {address: String(value)});
                queue.push(this);
            } else {
                held.delete(this);
                src.set.call(this, value);
            }
        }
    });

    window.Element.prototype.setAttribute = function (name, value) {
        if (this instanceof window.HTMLScriptElement && String(name).toLowerCase() === 'src') {
            this.src = value;
            return undefined;
        }
        return setAttribute.apply(this, arguments);
    };

    /** A script written in the page: it is taken out before it starts and a copy waits in its place. */
    function written(node) {
        var copy, i, address = node.getAttribute && node.getAttribute('src');

        if (node.nodeName !== 'SCRIPT' || !address || !node.hasAttribute('async') || !waits(node, address)) {
            return;
        }
        copy = document.createElement('script');
        for (i = 0; i < node.attributes.length; i++) {
            if (node.attributes[i].name !== 'src') {
                setAttribute.call(copy, node.attributes[i].name, node.attributes[i].value);
            }
        }
        held.set(copy, {address: address, parent: node.parentNode});
        queue.push(copy);
        node.addEventListener('beforescriptexecute', function (event) {
            event.preventDefault();
        });
        setAttribute.call(node, 'type', 'javascript/later');
        node.parentNode.removeChild(node);
    }

    observer = new MutationObserver(function (records) {
        var i, j;

        for (i = 0; i < records.length; i++) {
            for (j = 0; j < records[i].addedNodes.length; j++) {
                written(records[i].addedNodes[j]);
            }
        }
    });
    observer.observe(document, {childList: true, subtree: true});

    function next() {
        var node = queue.shift(), entry = node && held.get(node);

        if (!node) {
            return;
        }
        if (entry) {
            held.delete(node);
            src.set.call(node, entry.address);
            if (entry.parent) {
                (entry.parent.isConnected ? entry.parent : document.head || document.documentElement)
                    .appendChild(node);
            }
        }
        window.setTimeout(next, 0);
    }

    function release() {
        var i;

        if (open) {
            return;
        }
        open = true;
        observer.disconnect();
        for (i = 0; i < INPUTS.length; i++) {
            window.removeEventListener(INPUTS[i], release, true);
        }
        if (typeof window.requestIdleCallback === 'function') {
            window.requestIdleCallback(next, {timeout: 500});
        } else {
            window.setTimeout(next, 50);
        }
    }

    for (var i = 0; i < INPUTS.length; i++) {
        window.addEventListener(INPUTS[i], release, {capture: true, passive: true});
    }
    window.addEventListener('load', function () {
        window.setTimeout(release, WAIT);
    });
})(window, document);
