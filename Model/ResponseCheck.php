<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Model;

/**
 * The final-response check: is rustpack's own output still in the page the way it was written?
 * Other code may rewrite a page after it is rendered (minifiers, script movers, other bundlers).
 * Nothing here knows any of them: the check reads the page's script elements with a small HTML
 * tokenizer and looks only at rustpack's two marked tags and at what stands around them.
 * A problem is returned as one fixed word; the caller steps back for that page type.
 *
 * What it cannot see: the content of external scripts (left to the browser guard in fallback.js),
 * and anything that changes the response after this check ran.
 */
class ResponseCheck
{
    public const MARKER = 'data-rustpack';
    public const MARK_BUNDLES = 'bundles';
    public const MARK_FALLBACK = 'fallback';

    /** How the storefront injection encodes its data; an untouched page holds the map byte for byte. */
    public const JSON_FLAGS = JSON_HEX_TAG | JSON_HEX_AMP | JSON_HEX_APOS | JSON_HEX_QUOT | JSON_UNESCAPED_SLASHES;

    /** Every problem this check can report. */
    public const REASONS = [
        'marker-stripped', 'marker-duplicated', 'not-classic', 'bundles-changed', 'requirejs-missing',
        'bundles-after-requirejs', 'require-var-missing', 'fallback-missing', 'fallback-misplaced',
        'config-missing', 'config-before-fallback', 'foreign-loader', 'foreign-bundles',
    ];

    /** Elements whose content is text, never markup. */
    private const RAW_TEXT = '~<!--|</head(?=[\s/>])|<(script|style|textarea|title)(?=[\s/>])~i';

    private const ATTRIBUTE = '~\G[\s/]*+(?:(>)|([^\s"\'<>/=]++)'
        . '(?:\s*+=\s*+(?:"([^"]*+)"|\'([^\']*+)\'|([^\s"\'<>`]++)))?+)~';

    /** An inline script that replaces the RequireJS loader. */
    private const LOADER_REPLACED = '~\b(?:require|requirejs|context)\s*\.\s*load\s*=(?!=)~';

    /** An inline script that sets a `bundles` map; read on the script without its string contents. */
    private const BUNDLES_SET = '~(?:\bbundles|["\']bundles["\'])\s*[:=](?!=)~';

    /** A quoted string literal on one line; a backslash takes the next character with it. */
    private const STRING_LITERAL = '~"(?:[^"\\\\\n]++|\\\\.)*+"|\'(?:[^\'\\\\\n]++|\\\\.)*+\'~s';

    /**
     * The script elements of a page, in order.
     *
     * @param string $html
     * @return array{
     *     scripts: list<array{start: int, end: int, attrs: array<string, string>, text: string}>,
     *     headEnd: int
     * } headEnd: offset of the first `</head`, or -1
     */
    public function scripts(string $html): array
    {
        $scripts = [];
        $headEnd = -1;
        $pos = 0;
        while (preg_match(self::RAW_TEXT, $html, $m, PREG_OFFSET_CAPTURE, $pos)) {
            $at = (int) $m[0][1];
            $token = strtolower($m[0][0]);
            if ($token === '<!--') {
                $close = strpos($html, '-->', $at + 4);
                if ($close === false) {
                    break;
                }
                $pos = $close + 3;
                continue;
            }
            if ($token === '</head') {
                if ($headEnd < 0) {
                    $headEnd = $at;
                }
                $pos = $at + 6;
                continue;
            }
            $name = strtolower($m[1][0] ?? '');
            $tag = $this->attributes($html, $at + 1 + strlen($name));
            if ($tag === null) {
                $pos = $at + 1 + strlen($name);
                continue;
            }
            [$attrs, $open] = $tag;
            $close = stripos($html, '</' . $name, $open);
            $textEnd = $close === false ? strlen($html) : $close;
            $gt = $close === false ? false : strpos($html, '>', $close);
            $end = $gt === false ? strlen($html) : $gt + 1;
            if ($name === 'script') {
                $scripts[] = [
                    'start' => $at,
                    'end' => $end,
                    'attrs' => $attrs,
                    'text' => substr($html, $open, $textEnd - $open)
                ];
            }
            $pos = $end;
        }
        return ['scripts' => $scripts, 'headEnd' => $headEnd];
    }

    /**
     * The attributes of a start tag from `$pos` (just behind the tag name) and the offset behind its `>`.
     *
     * @param string $html
     * @param int $pos
     * @return array{0: array<string, string>, 1: int}|null null when the tag is malformed
     */
    private function attributes(string $html, int $pos): ?array
    {
        $attrs = [];
        while (preg_match(self::ATTRIBUTE, $html, $m, PREG_UNMATCHED_AS_NULL, $pos)) {
            $pos += strlen((string) $m[0]);
            if ($m[1] !== null) {
                return [$attrs, $pos];
            }
            $name = strtolower((string) $m[2]);
            if (!isset($attrs[$name])) {
                $attrs[$name] = html_entity_decode((string) ($m[3] ?? $m[4] ?? $m[5] ?? ''), ENT_QUOTES | ENT_HTML5);
            }
        }
        return null;
    }

    /**
     * Null when rustpack's output is intact, otherwise one of REASONS.
     *
     * @param string $html
     * @param array<string,string[]> $bundles the `bundles` map the injection wrote
     * @param string $requirejs the RequireJS file below the static context (`requirejs/require.min.js`)
     * @param string $fallback the fallback file below the static context
     * @param string $config the RequireJS config file below the static context (`requirejs-config.min.js`)
     * @return string|null
     */
    public function problem(string $html, array $bundles, string $requirejs, string $fallback, string $config): ?string
    {
        $parsed = $this->scripts($html);
        $scripts = $parsed['scripts'];
        $marked = [];
        $rjs = $fb = $cfg = null;
        foreach ($scripts as $i => $s) {
            if (($s['attrs'][self::MARKER] ?? null) === self::MARK_BUNDLES) {
                $marked[] = $i;
            }
            $src = $s['attrs']['src'] ?? null;
            if ($src === null) {
                continue;
            }
            $path = (string) strtok($src, '?#');
            $rjs ??= str_ends_with($path, '/' . $requirejs) ? $i : null;
            $fb ??= str_ends_with($path, '/' . $fallback) ? $i : null;
            $cfg ??= str_ends_with($path, '/' . $config) ? $i : null;
        }
        if (!$marked) {
            return 'marker-stripped';
        }
        if (count($marked) > 1) {
            return 'marker-duplicated';
        }
        $own = $marked[0];
        if (isset($scripts[$own]['attrs']['src']) || !$this->classic($scripts[$own])) {
            return 'not-classic';
        }
        $got = $this->bundles($scripts[$own]['text']);
        // the usual case is the very text that was written; only a rewritten one is decoded and compared
        if ($got === null || ($got !== json_encode($bundles, self::JSON_FLAGS)
            && (!is_array($decoded = json_decode($got, true))
                || $decoded != json_decode((string) json_encode($bundles), true)))
        ) {
            return 'bundles-changed';
        }
        if ($rjs === null) {
            return 'requirejs-missing';
        }
        if ($own > $rjs) {
            return 'bundles-after-requirejs';
        }
        $var = false;
        for ($i = 0; $i <= $own && !$var; $i++) {
            $var = $this->executes($scripts[$i])
                && preg_match('~\bvar\s+require\s*=(?!=)~', $scripts[$i]['text']) === 1;
        }
        if (!$var) {
            return 'require-var-missing';
        }
        if ($fb === null) {
            return 'fallback-missing';
        }
        if ($fb < $rjs) {
            return 'fallback-misplaced';
        }
        if ($cfg === null) {
            return 'config-missing';
        }
        if ($cfg < $fb) {
            return 'config-before-fallback';
        }
        // The loader set-up region: the head, and everything up to the RequireJS config file when
        // the scripts were moved out of the head. Between require.js and fallback.js an external
        // script is accepted unread; an inline one, here and in the whole region, must neither
        // replace the loader nor set a bundles map.
        $limit = max($parsed['headEnd'], $scripts[$cfg]['end']);
        foreach ($scripts as $i => $s) {
            if ($i === $own || $s['start'] >= $limit || !$this->executes($s)) {
                continue;
            }
            if (preg_match(self::LOADER_REPLACED, $s['text']) === 1) {
                return 'foreign-loader';
            }
            if (str_contains($s['text'], 'bundles')
                && preg_match(self::BUNDLES_SET, $this->withoutStringContents($s['text'])) === 1
            ) {
                return 'foreign-bundles';
            }
        }
        return null;
    }

    /**
     * The script text with every quoted string emptied, except a string that is the word `bundles`
     * itself (a quoted key). Text inside a string is data, not an assignment: a sentence such as
     * "two bundles: one price" must not count as a bundles map. Template literals and comments are
     * left as they are.
     *
     * @param string $text
     * @return string
     */
    private function withoutStringContents(string $text): string
    {
        return preg_replace_callback(
            self::STRING_LITERAL,
            static fn(array $m): string => substr($m[0], 1, -1) === 'bundles' ? $m[0] : '""',
            $text
        ) ?? $text;
    }

    /**
     * A classic script: no `type`, or `text/javascript`.
     *
     * @param array{attrs:array<string,string>} $script
     * @return bool
     */
    private function classic(array $script): bool
    {
        return in_array(strtolower(trim($script['attrs']['type'] ?? '')), ['', 'text/javascript'], true);
    }

    /**
     * An inline script the browser runs (a classic or module script, not a data block or template).
     *
     * @param array{attrs:array<string,string>} $script
     * @return bool
     */
    private function executes(array $script): bool
    {
        return !isset($script['attrs']['src'])
            && in_array(
                strtolower(trim($script['attrs']['type'] ?? '')),
                ['', 'text/javascript', 'application/javascript', 'module'],
                true
            );
    }

    /**
     * The `bundles` map inside rustpack's inline script: the JSON object behind the first
     * `"bundles":`, cut out by counting braces outside strings. No JavaScript is parsed; a script
     * rewritten so that the map cannot be cut out gives null.
     *
     * @param string $text
     * @return string|null
     */
    private function bundles(string $text): ?string
    {
        if (!preg_match('~"bundles"\s*:\s*(?=\{)~', $text, $m, PREG_OFFSET_CAPTURE)) {
            return null;
        }
        $start = (int) $m[0][1] + strlen($m[0][0]);
        $depth = 0;
        $n = strlen($text);
        // jumps from one brace or quote to the next; inside a string, to its closing quote
        for ($i = $start + strcspn($text, '"{}', $start); $i < $n; $i += 1 + strcspn($text, '"{}', $i + 1)) {
            $ch = $text[$i];
            if ($ch === '"') {
                $i = $this->stringEnd($text, $i, $n);
            } elseif ($ch === '{') {
                $depth++;
            } elseif (--$depth === 0) {
                return substr($text, $start, $i - $start + 1);
            }
        }
        return null;
    }

    /**
     * The offset of the quote that closes the JSON string opened at `$quote`, or `$n` when the text ends first.
     *
     * A backslash skips the next character.
     *
     * @param string $text
     * @param int $quote
     * @param int $n
     * @return int
     */
    private function stringEnd(string $text, int $quote, int $n): int
    {
        $i = $quote + 1 + strcspn($text, '"\\', $quote + 1);
        while ($i < $n && $text[$i] === '\\') {
            $i += 2 + strcspn($text, '"\\', min($n, $i + 2));
        }
        return $i;
    }
}
