<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Test\Unit\Model;

use PHPUnit\Framework\TestCase;
use Storeframe\Rustpack\Model\ResponseCheck;

/**
 * The final-response check of Model/ResponseCheck.php: a storefront page as the module writes it,
 * then the same page changed the ways other code can change it. Also times the check on a page of
 * realistic size.
 */
class ResponseCheckTest extends TestCase
{
    private const BASE = 'https://shop.test/static/version7/frontend/Acme/store/en_US/';
    private const RJS = 'requirejs/require.min.js';
    private const FALLBACK = 'Storeframe_Rustpack/js/fallback.min.js';
    private const CONFIG = 'requirejs-config.min.js';
    private const BUNDLES = [
        'rustpack/core.aaaa' => ['jquery', 'underscore', 'text!ui/template/a.html'],
        'rustpack/page_one.bbbb' => ['one/a', 'one/b'],
    ];

    /** @var ResponseCheck */
    private ResponseCheck $rc;

    /** @var string the inline script of the bundles tag, as the injection writes it */
    private string $inline;

    /** @var array<string, string> the parts of the page, by name, in the order Magento prints them */
    private array $parts;

    protected function setUp(): void
    {
        $this->rc = new ResponseCheck();
        $json = json_encode(
            ['bundles' => self::BUNDLES, 'paths' => (object) [], 'ctx' => 'frontend/Acme/store/en_US', 'g' => 1],
            JSON_HEX_TAG | JSON_HEX_AMP | JSON_HEX_APOS | JSON_HEX_QUOT | JSON_UNESCAPED_SLASHES
        );
        $this->inline = '(function(d){var r=window.require;'
            . 'if(!r||typeof r!=="object"||typeof window.requirejs!=="undefined"){return;}'
            . 'var b=r.bundles||{};for(var k in d.bundles){b[k]=d.bundles[k];}r.bundles=b;window.__rustpack=d;})('
            . $json . ');';
        $base = self::BASE;
        $this->parts = [
            'var' => '<script>var BASE_URL = "https://shop.test/"; var require = {"baseUrl": "' . $base
                . '"};</script>',
            'bundles' => '<script data-rustpack="bundles">' . $this->inline . '</script>',
            'css' => '<link rel="stylesheet" href="' . $base . 'css/styles.min.css"/>',
            'requirejs' => '<script type="text/javascript" src="' . $base . self::RJS . '"></script>',
            'fallback' => '<script type="text/javascript" src="' . $base . self::FALLBACK
                . '" data-rustpack="fallback"></script>',
            'resolver' => '<script type="text/javascript" src="' . $base . 'requirejs-min-resolver.min.js"></script>',
            'mixins' => '<script type="text/javascript" src="' . $base . 'mage/requirejs/mixins.min.js"></script>',
            'config' => '<script type="text/javascript" src="' . $base . self::CONFIG . '"></script>',
        ];
    }

    /**
     * A whole page from the parts; $change maps a part name to its replacement, 'head+' and 'body+' add markup.
     *
     * @param array<string, string> $change
     * @return string
     */
    private function pageOf(array $change = []): string
    {
        $head = '';
        foreach ($this->parts as $name => $html) {
            $head .= ($change[$name] ?? $html) . "\n";
        }
        return "<!doctype html>\n<html lang=\"en\"><head>\n"
            . "<meta charset=\"utf-8\"/><title>A page with a <script> in its title</title>\n"
            . '<!-- a comment with <script data-rustpack="bundles">x</script> inside -->' . "\n"
            . '<style>.x::after{content:"<script>"}</style>' . "\n" . $head . ($change['head+'] ?? '')
            . "</head>\n<body>\n"
            . '<textarea><script data-rustpack="bundles">not a script</script></textarea>' . "\n"
            . '<script type="text/x-magento-init">{"*": {"one/a": {"bundles": {"k": 1}}}}</script>' . "\n"
            . ($change['body+'] ?? '') . "<p>content</p></body></html>\n";
    }

    /**
     * The check's answer for a page with the bundles map and files the injection wrote.
     *
     * @param string $html
     * @return string|null
     */
    private function problem(string $html): ?string
    {
        return $this->rc->problem($html, self::BUNDLES, self::RJS, self::FALLBACK, self::CONFIG);
    }

    /**
     * The bundles tag around other inline text.
     *
     * @param string $text
     * @return string
     */
    private static function bundlesTag(string $text): string
    {
        return '<script data-rustpack="bundles">' . $text . '</script>';
    }

    public function testTokenizerReadsScriptElementsOnly(): void
    {
        // comments and text-only elements are not markup
        $t = $this->rc->scripts($this->pageOf());
        self::assertSame(8, count($t['scripts']), 'tokenizer: seven head scripts and one data block');
        self::assertSame(
            ['type' => 'text/javascript', 'src' => self::BASE . self::FALLBACK, 'data-rustpack' => 'fallback'],
            $t['scripts'][3]['attrs'],
            'tokenizer: attributes'
        );
        self::assertTrue(str_starts_with($t['scripts'][1]['text'], '(function(d){'), 'tokenizer: inline text');
        self::assertTrue($t['headEnd'] > $t['scripts'][6]['end'], 'tokenizer: head end found');
        $odd = $this->rc->scripts(
            '<SCRIPT  SRC=a.js data-x = \'1\' async></SCRIPT><script src="b.js?v=1&amp;w=2"/>'
            . 'var x = "</scr" + "ipt>";</script><script>unclosed'
        );
        self::assertSame(
            ['src' => 'a.js', 'data-x' => '1', 'async' => ''],
            $odd['scripts'][0]['attrs'],
            'tokenizer: upper case, unquoted, single quoted, no value'
        );
        self::assertSame(
            ['b.js?v=1&w=2', 'var x = "</scr" + "ipt>";'],
            [$odd['scripts'][1]['attrs']['src'], $odd['scripts'][1]['text']],
            'tokenizer: entities decoded, a slash before > does not close a script'
        );
        self::assertSame(
            [3, 'unclosed'],
            [count($odd['scripts']), $odd['scripts'][2]['text'] ?? null],
            'tokenizer: an unclosed script runs to the end'
        );
        self::assertSame(-1, $odd['headEnd'], 'tokenizer: no head end');
        self::assertSame(
            0,
            count($this->rc->scripts('<!-- <script>a</script>')['scripts']),
            'tokenizer: an unclosed comment hides the rest'
        );
    }

    public function testThePageAsWrittenHasNoProblem(): void
    {
        self::assertNull($this->problem($this->pageOf()), 'intact page');
        self::assertNull(
            $this->problem($this->pageOf(
                ['bundles' => '<script type="text/javascript" data-rustpack="bundles">' . $this->inline . '</script>']
            )),
            'intact page, script type written out'
        );
        self::assertNull(
            $this->problem(str_replace('<script', '<script nonce="abc123"', $this->pageOf())),
            'intact page, a nonce added to the tags'
        );
        self::assertNull(
            $this->problem($this->pageOf(
                ['bundles' => self::bundlesTag(str_replace(['":', ',"'], ['" : ', ', "'], $this->inline))]
            )),
            'intact page, whitespace added inside the JSON'
        );
        self::assertNull(
            $this->problem(str_replace('.min.js"', '.min.js?v=3"', $this->pageOf())),
            'intact page, query string on the files'
        );
    }

    public function testTheMarker(): void
    {
        self::assertSame(
            'marker-stripped',
            $this->problem($this->pageOf(['bundles' => '<script>' . $this->inline . '</script>'])),
            'marker stripped'
        );
        self::assertSame('marker-stripped', $this->problem($this->pageOf(['bundles' => ''])), 'bundles script removed');
        self::assertSame(
            'marker-duplicated',
            $this->problem($this->pageOf(['body+' => $this->parts['bundles']])),
            'marker twice'
        );
        self::assertSame(
            'marker-stripped',
            $this->problem($this->pageOf(['bundles' => ''])),
            'only the copy in a comment and in a textarea is left'
        );
    }

    public function testStillAClassicInlineScript(): void
    {
        self::assertSame(
            'not-classic',
            $this->problem($this->pageOf(
                ['bundles' => '<script type="text/x-magento-template" data-rustpack="bundles">' . $this->inline
                    . '</script>']
            )),
            'made a template'
        );
        self::assertSame(
            'not-classic',
            $this->problem($this->pageOf(
                ['bundles' => '<script type="module" data-rustpack="bundles">' . $this->inline . '</script>']
            )),
            'made a module'
        );
        self::assertSame(
            'not-classic',
            $this->problem($this->pageOf(
                ['bundles' => '<script src="' . self::BASE . 'merged.js" data-rustpack="bundles"></script>']
            )),
            'moved into a file'
        );
    }

    public function testTheBundlesMap(): void
    {
        $other = str_replace('"one/b"', '"one/c"', $this->inline);
        self::assertSame(
            'bundles-changed',
            $this->problem($this->pageOf(['bundles' => self::bundlesTag($other)])),
            'an id changed'
        );
        self::assertSame(
            'bundles-changed',
            $this->problem($this->pageOf(
                ['bundles' => self::bundlesTag(str_replace('"bundles":', 'bundles:', $this->inline))]
            )),
            'keys unquoted by a minifier'
        );
        self::assertSame(
            'bundles-changed',
            $this->problem($this->pageOf(['bundles' => self::bundlesTag('')])),
            'content emptied'
        );
        self::assertSame(
            'bundles-changed',
            $this->problem($this->pageOf(
                ['bundles' => self::bundlesTag(substr($this->inline, 0, (int) strpos($this->inline, '"one/b"')))]
            )),
            'cut off inside the JSON'
        );
        $reordered = json_encode(
            ['bundles' => array_reverse(self::BUNDLES, true), 'ctx' => 'x'],
            JSON_UNESCAPED_SLASHES
        );
        self::assertNull(
            $this->problem($this->pageOf(
                ['bundles' => self::bundlesTag('var require=window.require;(function(d){})(' . $reordered . ');')]
            )),
            'same map in another key order'
        );
    }

    public function testTheCutAroundTheMapCopesWithOddCharacters(): void
    {
        // braces, quotes and backslashes inside ids
        $odd = ['rustpack/core.aaaa' => ['a}b', 'c{d', 'e"f', 'g\\', 'h\\"}', ''], 'k}"' => ['{']];
        $oddJson = json_encode(['bundles' => $odd, 'ctx' => '}{"'], JSON_UNESCAPED_SLASHES);
        $oddPage = $this->pageOf(['bundles' => self::bundlesTag('(function(d){})(' . $oddJson . ');')]);
        self::assertNull(
            $this->rc->problem($oddPage, $odd, self::RJS, self::FALLBACK, self::CONFIG),
            'odd characters in the map: equal'
        );
        self::assertSame(
            'bundles-changed',
            $this->rc->problem(
                $oddPage,
                ['k}"' => ['{']] + $odd + ['x' => []],
                self::RJS,
                self::FALLBACK,
                self::CONFIG
            ),
            'odd characters in the map: a difference is still seen'
        );
        self::assertSame(
            'bundles-changed',
            $this->problem($this->pageOf(['bundles' => self::bundlesTag('x({"bundles":{"a":["b\\"]}})')])),
            'a string that never closes'
        );
    }

    public function testOrderOfTheLoaderParts(): void
    {
        // var require, bundles, require.js, fallback.js, config
        $p = $this->parts;
        self::assertSame(
            'requirejs-missing',
            $this->problem($this->pageOf(['requirejs' => '<script src="' . self::BASE . 'merged-abc.js"></script>'])),
            'require.js gone'
        );
        self::assertSame(
            'bundles-after-requirejs',
            $this->problem($this->pageOf(['bundles' => '', 'css' => $p['requirejs'], 'requirejs' => $p['bundles']])),
            'bundles behind require.js'
        );
        self::assertSame(
            'require-var-missing',
            $this->problem($this->pageOf(['var' => '<script>var BASE_URL = "https://shop.test/";</script>'])),
            'var require gone'
        );
        self::assertSame(
            'require-var-missing',
            $this->problem($this->pageOf(['var' => '', 'css' => $p['var']])),
            'var require behind the bundles script'
        );
        self::assertNull(
            $this->problem($this->pageOf(
                ['var' => '<script>var isSomePage = true; var require = {"baseUrl": "' . self::BASE . '"};</script>']
            )),
            'var require prefixed by other code'
        );
        self::assertSame(
            'require-var-missing',
            $this->problem($this->pageOf(['var' => '<script type="text/template">var require = {};</script>'])),
            'var require in a data block only'
        );
        self::assertSame('fallback-missing', $this->problem($this->pageOf(['fallback' => ''])), 'fallback.js gone');
        self::assertNull(
            $this->problem($this->pageOf(
                ['fallback' => '<script src="' . self::BASE . self::FALLBACK . '"></script>']
            )),
            'fallback.js found by its file when its marker is stripped'
        );
        self::assertSame(
            'fallback-misplaced',
            $this->problem($this->pageOf(['css' => $p['fallback'], 'fallback' => ''])),
            'fallback.js before require.js'
        );
        self::assertSame('config-missing', $this->problem($this->pageOf(['config' => ''])), 'config gone');
        self::assertSame(
            'config-before-fallback',
            $this->problem($this->pageOf(['requirejs' => $p['requirejs'] . $p['config'], 'config' => ''])),
            'config before fallback.js'
        );
    }

    public function testScriptsBetweenRequireJsAndFallback(): void
    {
        $between = fn(string $html): string => $this->pageOf(['requirejs' => $this->parts['requirejs'] . "\n" . $html]);
        self::assertSame(
            'foreign-loader',
            $this->problem($between(
                '<script>var keep = require.load; require.load = function (c, n, u) { return keep(c, n, u); };</script>'
            )),
            'inline script there that replaces the loader'
        );
        self::assertSame(
            'foreign-loader',
            $this->problem($between('<script>requirejs.load=function(){}</script>')),
            'inline script there that replaces the loader, minified'
        );
        self::assertSame(
            'foreign-bundles',
            $this->problem($between('<script>require.config({bundles: {"other/build": ["a"]}});</script>')),
            'inline script there that adds bundles'
        );
        self::assertNull(
            $this->problem($between(
                '<script>window.dataLayer = window.dataLayer || []; '
                . 'if (require.load === undefined) { console.log("x"); }</script>'
            )),
            'inline script there that does neither'
        );
        self::assertNull(
            $this->problem($between('<script type="application/json">{"bundles": {"a": ["b"]}}</script>')),
            'inline data block there'
        );
        self::assertNull(
            $this->problem($between('<script src="https://other.test/loader.js"></script>')),
            'external script there is not read'
        );
        self::assertNull(
            $this->problem($this->pageOf(
                ['mixins' => '<script src="' . self::BASE . 'Magento_Csp/js/sri.min.js"></script>']
            )),
            'integrity script between fallback.js and the config'
        );
    }

    public function testAnotherBundlesMapOrLoaderInTheLoaderSetUp(): void
    {
        self::assertSame(
            'foreign-bundles',
            $this->problem($this->pageOf(
                ['var' => '<script>var require = {"baseUrl": "' . self::BASE
                    . '", "bundles": {"other/build": ["a"]}};</script>']
            )),
            'foreign bundles in var require'
        );
        self::assertSame(
            'foreign-bundles',
            $this->problem($this->pageOf(
                ['head+' => '<script>require.config({"bundles":{"other/build":["a"]}});</script>']
            )),
            'foreign bundles script later in the head'
        );
        self::assertSame(
            'foreign-loader',
            $this->problem($this->pageOf(['head+' => '<script>require.load = myLoader;</script>'])),
            'foreign loader later in the head'
        );
        self::assertNull(
            $this->problem($this->pageOf(
                ['head+' => '<script>if (require.load == null || x.bundles === 1) { }</script>']
            )),
            'a comparison is not an assignment'
        );
        self::assertNull(
            $this->problem($this->pageOf(
                ['body+' => '<script>var shop = {bundles: ["a"]}; context.load = 1;</script>']
            )),
            'the same words in the body are outside the loader set-up'
        );
    }

    public function testTheWordBundlesInsideAStringIsNotABundlesMap(): void
    {
        $head = fn(string $script): ?string => $this->problem($this->pageOf(['head+' => $script]));
        self::assertNull(
            $head('<script>dataLayer.push({"search_term":"cheap bundles: 3 for 2"});</script>'),
            'text in a double-quoted string'
        );
        self::assertNull(
            $head("<script>var title = 'Our bundles = more value', n = 1;</script>"),
            'text in a single-quoted string'
        );
        self::assertNull(
            $head('<script>var t = "say \\"hi\\", bundles: two"; var u = \'it\\\'s bundles: one\';</script>'),
            'escaped quotes do not end the string'
        );
        self::assertNull(
            $head('<script>track({"category":"bundles"}); var list = ["bundles", "kits"];</script>'),
            'the word as a value is not a key'
        );
        self::assertSame(
            'foreign-bundles',
            $head('<script>var note = "cheap bundles: 3 for 2"; require.config({"bundles":{"o/b":["a"]}});</script>'),
            'a real map after such a string is still found'
        );
        self::assertSame(
            'foreign-bundles',
            $head("<script>var a = 'x\\\\'; require.config({'bundles': {'o/b': ['a']}});</script>"),
            'a string that ends in a backslash pair is closed; the single-quoted key behind it counts'
        );
        self::assertSame(
            'foreign-bundles',
            $head("<script>// it's here\nrequire.config({bundles: {\"o/b\": [\"a\"]}});\nvar s = 'x';</script>"),
            'a lone quote does not open a string that runs past its line'
        );
    }

    public function testScriptsMovedToTheEndOfTheBody(): void
    {
        // same relative order: still intact, and the region follows them
        $p = $this->parts;
        $moved = static function (string $extra = '') use ($p): string {
            return '<!doctype html><html><head><title>t</title>' . $p['css'] . "</head><body><p>content</p>\n"
                . $p['var'] . $p['bundles'] . $p['requirejs'] . $p['fallback'] . $extra . $p['mixins'] . $p['config']
                . '</body></html>';
        };
        self::assertNull($this->problem($moved()), 'scripts moved to the bottom');
        self::assertSame(
            'foreign-bundles',
            $this->problem($moved('<script>require.config({bundles:{"o/b":["a"]}})</script>')),
            'scripts moved to the bottom, foreign bundles among them'
        );
    }

    public function testEveryReasonIsOneOfTheFixedWords(): void
    {
        self::assertSame(13, count(array_unique(ResponseCheck::REASONS)), 'fixed words');
    }

    /**
     * About 115 KB of markup with 60 script elements: a page of realistic size.
     *
     * @return string
     */
    private function bigPage(): string
    {
        $filler = '';
        for ($i = 0; $i < 52; $i++) {
            $filler .= '<div class="block block-' . $i . '">'
                . str_repeat('<a href="/p/' . $i . '"><span>product name</span></a>', 45) . '</div>'
                . '<script type="text/x-magento-init">{"#el' . $i . '": {"one/widget": {"id": ' . $i . '}}}</script>'
                . "\n";
        }
        return $this->pageOf(['body+' => $filler]);
    }

    public function testAPageOfRealisticSize(): void
    {
        $big = $this->bigPage();
        self::assertNull($this->problem($big), 'big page: intact');
        self::assertSame(
            [true, 60],
            [strlen($big) > 110000 && strlen($big) < 125000, count($this->rc->scripts($big)['scripts'])],
            'big page: about 115 KB, 60 scripts'
        );
    }

    /**
     * Wall-clock bound, so it depends on the machine and its load: left out of the default run.
     * Run it with RUSTPACK_PERFORMANCE=1 and --group performance (see README).
     *
     * @group performance
     */
    #[\PHPUnit\Framework\Attributes\Group('performance')]
    public function testCostOnAPageOfRealisticSize(): void
    {
        if (getenv('RUSTPACK_PERFORMANCE') !== '1') {
            self::markTestSkipped('performance check: set RUSTPACK_PERFORMANCE=1 to run it');
        }
        $big = $this->bigPage();
        $times = [];
        for ($i = 0; $i < 201; $i++) {
            $t0 = hrtime(true);
            $this->problem($big);
            $times[] = (hrtime(true) - $t0) / 1e6;
        }
        sort($times);
        self::assertTrue($times[100] <= 1.0, 'big page: median check time at most 1 ms');
    }
}
