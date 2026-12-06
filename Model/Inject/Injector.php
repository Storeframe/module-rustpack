<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Model\Inject;

use Magento\Backend\Model\UrlInterface as BackendUrl;
use Magento\Csp\Model\SubresourceIntegrityRepositoryPool;
use Magento\Framework\App\RequestInterface;
use Magento\Framework\View\Asset\Repository as AssetRepository;
use Magento\Framework\View\Element\AbstractBlock;
use Magento\Framework\View\Helper\SecureHtmlRenderer;
use Magento\Framework\View\Page\Config as PageConfig;
use Magento\RequireJs\Block\Html\Head\Config as RequireJsHeadConfig;
use Magento\Store\Model\StoreManagerInterface;
use Storeframe\Rustpack\Model\DevPageCache;
use Storeframe\Rustpack\Model\PageState;
use Storeframe\Rustpack\Model\ResponseCheck;
use Storeframe\Rustpack\Model\SelfCheck;
use Storeframe\Rustpack\Model\StepBack;
use Storeframe\Rustpack\Model\StorefrontPage;

/**
 * The page injection, started by Observer/InjectBundles.php for admin and storefront pages, each
 * behind its own switch. After the `require.js` block renders `var require = {...}`, the observer
 * appends what this returns: one inline script that adds a `bundles` key for core + this page's handles, and inserts
 * the browser fallback directly after the RequireJS file. Returns nothing unless every check holds.
 * Storefront (switch `rustpack/storefront/enabled`, per store view): the area is read from the
 * page's own static URL. A page with a handle of the exclusion list, or whose page type is stepped
 * back (Model/StepBack), gets nothing. The inline script and the fallback tag carry the
 * `data-rustpack` marker; the fallback tag is not an asset of the page but is written into the
 * rendered head by Plugin/PlaceFallback; the page is told to run the browser guard (`g`); the
 * preload links are link assets behind the page's own files, without a priority hint. No report
 * URL, no admin feature. What was written is kept in Model/PageState for the final-response check.
 * The admin page also gets the admin error counter URL and its own context for fallback.js reports and,
 * when it may embed the Page Builder stage, the stage bundle's ids (data only: the events the
 * sandboxed stage hands to this page may name that bundle).
 * Stores > Configuration is one handle for every section; its section bundle (manifest key
 * `<handle>.<section>`) is added for the request's `section` only.
 * Build flags recorded in the manifest (rustpack 0.4.0): `preload` adds `<link rel=preload>` for the
 * page's bundles after the script; `idle_prefetch` gives fallback.js this deploy's version and the
 * page's manifest keys, so it can fetch the next deploy's bundles when the tab is idle.
 * Loading order (switch `rustpack/admin/paint_first`, only while rustpack is enabled): the preload
 * links are not written here, in front of the whole head, with high priority; they are added to the
 * page's own head assets as link assets, which Magento renders after the page's CSS and scripts,
 * and they carry no priority hint. The page also gets `pf`, which makes fallback.js start the
 * bundles only after the first paint of the page's content. One rule for every page.
 * Prerender (switch `rustpack/admin/prerender`, only while rustpack is enabled): the page gets `pr`,
 * which makes fallback.js insert one Speculation Rules block; Observer/MarkBack writes the Back
 * address it reads and Observer/GuardPrerender refuses what must not be prepared.
 * A theme or language the deploy built no bundles for (not in use, Model/InUse) is a failed check
 * like any other: nothing is added.
 * Outside production mode with the full page cache on, a storefront page the cache may store gets
 * nothing (Model/DevPageCache): a stored page would keep its bundle links after a source file changed.
 * Behaviour features (rustpack 0.5.0): a bundle holding code of a feature the deploy applied but
 * that is switched off now is left out (core: no bundles at all), so the page loads the stock files.
 */
class Injector
{
    private const REQUIRE_JS_ASSET = 'requirejs/require.js';
    public const FALLBACK_ASSET = 'Storeframe_Rustpack::js/fallback.js';
    /** The fallback file below a static context, without `.js` / `.min.js`. */
    private const FALLBACK_FILE = 'Storeframe_Rustpack/js/fallback';
    private const STOREFRONT_AREA = 'frontend';
    /** The Page Builder stage iframe is its own page with this handle; it reports through the parent. */
    private const STAGE_HANDLE = 'pagebuilder_stage_render';
    /** Modules that open the stage; a page whose bundles hold one of them may embed it. */
    private const STAGE_OPENERS = [
        'Magento_PageBuilder/js/page-builder',
        'Magento_PageBuilder/js/form/element/wysiwyg'
    ];
    /** The configuration form; the controller sets `section` (the first allowed one when absent) before rendering. */
    private const CONFIG_HANDLE = 'adminhtml_system_config_edit';
    /** Magento_Csp's script that puts `integrity` on RequireJS script nodes (payment pages). */
    private const SRI_ASSET = 'Magento_Csp::js/sri.js';
    /**
     * Content type of the preload link assets: not one of Magento's own types, so they render after the
     * head's CSS and scripts.
     */
    private const PRELOAD_TYPE = 'preload';

    /**
     * @param SelfCheck $selfCheck
     * @param PageConfig $pageConfig
     * @param AssetRepository $assetRepository
     * @param SecureHtmlRenderer $secureRenderer
     * @param BackendUrl $backendUrl
     * @param RequestInterface $request
     * @param SubresourceIntegrityRepositoryPool $integrityRepositoryPool
     * @param PageState $pageState
     * @param StepBack $stepBack
     * @param StoreManagerInterface $storeManager
     * @param StorefrontPage $storefrontPage
     * @param DevPageCache $devPageCache
     */
    public function __construct(
        private readonly SelfCheck $selfCheck,
        private readonly PageConfig $pageConfig,
        private readonly AssetRepository $assetRepository,
        private readonly SecureHtmlRenderer $secureRenderer,
        private readonly BackendUrl $backendUrl,
        private readonly RequestInterface $request,
        private readonly SubresourceIntegrityRepositoryPool $integrityRepositoryPool,
        private readonly PageState $pageState,
        private readonly StepBack $stepBack,
        private readonly StoreManagerInterface $storeManager,
        private readonly StorefrontPage $storefrontPage,
        private readonly DevPageCache $devPageCache
    ) {
    }

    /**
     * The markup to append after the `require.js` block, or null when a check does not hold.
     *
     * @param AbstractBlock $block
     * @return string|null
     */
    public function inject(AbstractBlock $block): ?string
    {
        $layout = $block->getLayout();
        if (!$layout->getBlock('requirejs-config') instanceof RequireJsHeadConfig) {
            return null;
        }
        $assets = $this->pageConfig->getAssetCollection();
        if (!$assets->has(self::REQUIRE_JS_ASSET)) {
            return null;
        }
        // Same call the template uses for baseUrl: .../static/version<v>/<area>/<Vendor>/<theme>/<locale>/
        $baseUrl = (string) $block->getViewFileUrl('/');
        if (!preg_match('#/' . SelfCheck::CONTEXT_PARTS . '/?\z#', $baseUrl, $mm)) {
            return null;
        }
        $storefront = $mm[1] === self::STOREFRONT_AREA;
        if ($storefront ? !$this->selfCheck->isStorefrontEnabled() : !$this->selfCheck->isAdminEnabled()) {
            return null;
        }
        if (($storefront
            ? $this->selfCheck->storefrontSettingsProblem()
            : $this->selfCheck->settingsProblem()) !== null
        ) {
            return null;
        }
        $context = $mm[1] . '/' . $mm[2] . '/' . $mm[3] . '/' . $mm[4];
        $handles = $layout->getUpdate()->getHandles();
        if ($storefront) {
            if (array_intersect($handles, $this->selfCheck->excludedHandles())) {
                return null;
            }
            if ($this->devPageCache->keepsBundlesOff($layout)) {
                return null;
            }
            // the small per-page-type entry, never the whole manifest (Model/StorefrontPage)
            $check = $this->storefrontPage->get($context, $handles);
            if ($check === null) {
                return null;
            }
            $selected = $check['selected'];
            $stale = [];
        } else {
            $check = $this->selfCheck->context($context);
            if (empty($check['ok'])) {
                return null;
            }
            $selected = ['core' => $check['core']];
            foreach ($handles as $handle) {
                if (!str_contains((string) $handle, '.') && isset($check['handles'][$handle])) {
                    $selected[(string) $handle] = $check['handles'][$handle];
                }
            }
            $stale = $this->selfCheck->staleBundles($check);
            if (in_array('core', $stale, true)) {
                return null;
            }
            foreach ($stale as $key) {
                unset($selected[$key]);
            }
        }
        if (in_array(self::CONFIG_HANDLE, $handles, true)) {
            $section = $this->request->getParam('section');
            if (is_string($section) && preg_match('#^[A-Za-z0-9_]{1,64}\z#', $section)) {
                $key = self::CONFIG_HANDLE . '.' . $section;
                if (isset($check['handles'][$key]) && !in_array($key, $stale, true)) {
                    $selected[$key] = $check['handles'][$key];
                }
            }
        }
        $bundles = [];
        $paths = [];
        $seen = [];
        $files = [];
        foreach ($selected as $bundle) {
            if (!is_array($bundle) || !preg_match(SelfCheck::NAME_PATTERN, (string) $bundle['id'])
                || str_contains($bundle['id'], '..')
                || !preg_match(SelfCheck::NAME_PATTERN, (string) ($bundle['file'] ?? ''))
                || str_contains((string) $bundle['file'], '/')
            ) {
                return null;
            }
            $ids = [];
            foreach ($bundle['modules'] as $id) {
                if (isset($seen[$id])) {
                    continue;
                }
                if (!preg_match(SelfCheck::ID_PATTERN, $id) || str_contains($id, '..')) {
                    return null;
                }
                $seen[$id] = true;
                $ids[] = $id;
                if (isset($bundle['paths'][$id])) {
                    $p = (string) $bundle['paths'][$id];
                    if (!preg_match(SelfCheck::NAME_PATTERN, $p) || str_contains($p, '..')) {
                        return null;
                    }
                    $paths[$id] = $p;
                }
            }
            if ($ids) {
                $bundles[$bundle['id']] = $ids;
                $files[] = (string) $bundle['file'];
            }
        }
        if (!$bundles) {
            return null;
        }
        if ($storefront) {
            return $this->storefront(
                $baseUrl,
                $context,
                $check,
                $bundles,
                $paths,
                $files,
                $this->pageKey($selected, $bundles)
            );
        }
        $relay = [];
        $stage = in_array(self::STAGE_HANDLE, $stale, true) ? null : ($check['handles'][self::STAGE_HANDLE] ?? null);
        if (is_array($stage) && !isset($bundles[$stage['id']])
            && array_intersect_key(array_flip(self::STAGE_OPENERS), $seen)
        ) {
            foreach ($stage['modules'] as $id) {
                if (!preg_match(SelfCheck::ID_PATTERN, $id) || str_contains($id, '..')) {
                    return null;
                }
            }
            $relay[$stage['id']] = array_values($stage['modules']);
        }
        $features = (array) ($check['features'] ?? []);
        $data = [
            'bundles' => $bundles,
            'paths' => (object) $paths,
            'ctx' => $context,
            'report' => $this->backendUrl->getUrl('rustpack/report/index'),
            'relay' => (object) $relay,
        ];
        if (!empty($features['idle_prefetch']) && !empty($check['index'])) {
            // idle prefetch of the next deploy's bundles: this deploy and this page's manifest keys
            $data['v'] = (string) $check['version'];
            $data['h'] = array_values(array_filter(
                array_keys($selected),
                static fn($k) => $k !== 'core' && isset($bundles[$selected[$k]['id']])
            ));
        }
        $paintFirst = $this->selfCheck->isPaintFirstEnabled();
        if ($paintFirst) {
            $data['pf'] = 1;
        }
        if ($this->selfCheck->isPrerenderEnabled()) {
            $data['pr'] = 1;
        }
        $json = json_encode(
            $data,
            JSON_HEX_TAG | JSON_HEX_AMP | JSON_HEX_APOS | JSON_HEX_QUOT | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR
        );
        $fallback = $this->assetRepository->createAsset(self::FALLBACK_ASSET);
        $assets->insert($fallback->getFilePath(), $fallback, self::REQUIRE_JS_ASSET);
        if (!$assets->has($fallback->getFilePath())) {
            return null;
        }
        $html = $this->secureRenderer->renderTag('script', [], $this->script($json), false);
        if (!empty($features['preload'])) {
            foreach ($this->preloads($baseUrl, $context, $files, $assets->has(self::SRI_ASSET)) as $file => $attrs) {
                if ($paintFirst) {
                    $href = $attrs['href'];
                    unset($attrs['href']);
                    $this->pageConfig->addRemotePageAsset(
                        $href,
                        self::PRELOAD_TYPE,
                        ['attributes' => $attrs],
                        'rustpack-preload/' . $file
                    );
                } else {
                    // today's tag, attribute for attribute
                    $html .= $this->secureRenderer->renderTag(
                        'link',
                        ['rel' => 'preload', 'as' => 'script', 'fetchpriority' => 'high'] + $attrs,
                        null,
                        false
                    );
                }
            }
        }
        return $html;
    }

    /**
     * The inline script: adds the page's bundles to `var require` and hands the data to fallback.js.
     *
     * @param string $json
     * @return string
     */
    private function script(string $json): string
    {
        return '(function(d){var r=window.require;'
            . 'if(!r||typeof r!=="object"||typeof window.requirejs!=="undefined"){return;}'
            . 'var b=r.bundles||{};for(var k in d.bundles){b[k]=d.bundles[k];}r.bundles=b;window.__rustpack=d;'
            . '})(' . $json . ');';
    }

    /**
     * The manifest key a page counts under: its last handle bundle, else `core`.
     *
     * @param array<string,mixed> $selected manifest key => bundle
     * @param array<string,string[]> $bundles bundle id => ids written into the page
     * @return string
     */
    private function pageKey(array $selected, array $bundles): string
    {
        $page = 'core';
        foreach ($selected as $key => $bundle) {
            if ($key !== 'core' && isset($bundles[$bundle['id']])) {
                $page = (string) $key;
            }
        }
        return $page;
    }

    /**
     * The storefront page.
     *
     * Marked inline script, marked fallback tag for Plugin/PlaceFallback,
     * preload links behind the page's own files, and the record for the final-response check.
     *
     * @param string $baseUrl
     * @param string $context
     * @param array<string,mixed> $check
     * @param array<string,string[]> $bundles
     * @param array<string,string> $paths
     * @param string[] $files
     * @param string $page
     * @return string|null
     */
    private function storefront(
        string $baseUrl,
        string $context,
        array $check,
        array $bundles,
        array $paths,
        array $files,
        string $page
    ): ?string {
        $requirejs = (string) ($check['requirejs'] ?? '');
        if ($requirejs === '' || empty($check['fallback'])) {
            return null;
        }
        $store = (string) $this->storeManager->getStore()->getCode();
        if ($this->stepBack->reason($context, $store, $page) !== null) {
            return null;
        }
        $min = str_ends_with($requirejs, '.min.js') ? '.min.js' : '.js';
        $fallback = self::FALLBACK_FILE . $min;
        $assets = $this->pageConfig->getAssetCollection();
        $sri = $assets->has(self::SRI_ASSET);
        $attrs = ['type' => 'text/javascript', 'src' => rtrim($baseUrl, '/') . '/' . $fallback];
        $hash = $sri
            ? $this->integrityRepositoryPool->get($context)->getByPath($context . '/' . $fallback)?->getHash()
            : null;
        if (is_string($hash) && $hash !== '') {
            $attrs['integrity'] = $hash;
            $attrs['crossorigin'] = 'anonymous';
        }
        $attrs[ResponseCheck::MARKER] = ResponseCheck::MARK_FALLBACK;
        $json = json_encode(
            ['bundles' => $bundles, 'paths' => (object) $paths, 'ctx' => $context, 'g' => 1],
            ResponseCheck::JSON_FLAGS | JSON_THROW_ON_ERROR
        );
        $html = $this->secureRenderer->renderTag(
            'script',
            [ResponseCheck::MARKER => ResponseCheck::MARK_BUNDLES],
            $this->script($json),
            false
        );
        if (!empty($check['features']['preload'])) {
            foreach ($this->preloads($baseUrl, $context, $files, $sri) as $file => $link) {
                $href = $link['href'];
                unset($link['href']);
                $this->pageConfig->addRemotePageAsset(
                    $href,
                    self::PRELOAD_TYPE,
                    ['attributes' => $link],
                    'rustpack-preload/' . $file
                );
            }
        }
        $this->pageState->set([
            'context' => $context,
            'store' => $store,
            'page' => $page,
            'bundles' => $bundles,
            'requirejs' => $requirejs,
            'config' => 'requirejs-config' . $min,
            'fallback' => $fallback,
            'fallbackTag' => $this->secureRenderer->renderTag('script', $attrs, null, false),
        ]);
        return $html;
    }

    /**
     * The attributes of one `<link rel=preload>` per bundle of this page, with the URL RequireJS
     * will request. On pages whose scripts get SRI from Magento_Csp's sri.js, each link carries the
     * same integrity value sri.js puts on the script node and `crossorigin="anonymous"` like the
     * node; a bundle with no stored hash gets neither, as sri.js does. Otherwise the browser would
     * fetch it twice.
     *
     * @param string $baseUrl
     * @param string $context
     * @param string[] $files
     * @param bool $sri
     * @return array<string, array<string, string>> file => attributes
     */
    private function preloads(string $baseUrl, string $context, array $files, bool $sri): array
    {
        $repository = $sri ? $this->integrityRepositoryPool->get($context) : null;
        $links = [];
        foreach ($files as $file) {
            $attrs = ['rel' => 'preload', 'as' => 'script', 'href' => rtrim($baseUrl, '/') . '/rustpack/' . $file];
            $hash = $repository?->getByPath($context . '/rustpack/' . $file)?->getHash();
            if (is_string($hash) && $hash !== '') {
                $attrs['integrity'] = $hash;
                $attrs['crossorigin'] = 'anonymous';
            }
            $links[$file] = $attrs + ['data-rustpack' => 'preload'];
        }
        return $links;
    }
}
