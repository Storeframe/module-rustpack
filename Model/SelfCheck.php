<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Model;

use Magento\Framework\App\CacheInterface;
use Magento\Framework\App\Config\ScopeConfigInterface;
use Magento\Framework\App\Filesystem\DirectoryList;
use Magento\Framework\App\State;
use Magento\Framework\App\View\Deployment\Version\StorageInterface as VersionStorage;
use Magento\Framework\Filesystem;
use Magento\Store\Model\ScopeInterface;

/**
 * Whether the bundles of one area/theme/locale may be used: settings, manifest, deploy version,
 * every listed file's sha256 and the served RequireJS file. The manifest part is cached per deploy
 * version and context, until a build changes the files (`invalidate()`). Also every switch of the
 * module, admin and storefront. Every switch is on by default (etc/config.xml) and stays as an
 * off-switch.
 * Outside production mode (developer or default mode) nothing is cached or stamped: a context is
 * checked once per request (kept in this object) against the files its build examined
 * (`rustpack/dev-sources.json`, written by `rustpack:build` in that mode), by size and modification
 * time only, and against the RequireJS files by content.
 */
class SelfCheck
{
    public const XML_ADMIN_ENABLED = 'rustpack/admin/enabled';

    /** Loading order: the page's own head files first, bundles run after the first paint. Default on. */
    public const XML_PAINT_FIRST = 'rustpack/admin/paint_first';

    /**
     * The browser prepares the next admin page ahead of the click (Speculation Rules) behind a server guard.
     * Default on.
     */
    public const XML_PRERENDER = 'rustpack/admin/prerender';

    /** Storefront pages get the bundles; store-view scope, default on. */
    public const XML_STOREFRONT_ENABLED = 'rustpack/storefront/enabled';

    /** The static content deploy builds the bundles of the storefront themes; default scope, default on. */
    public const XML_STOREFRONT_BUILD = 'rustpack/storefront/build';

    /** Layout handles whose pages get no bundles (one per line or comma separated); store-view scope, default empty. */
    public const XML_STOREFRONT_EXCLUDE = 'rustpack/storefront/exclude_handles';

    /** The binary's marker word for a theme whose pages do not load RequireJS (rustpack 0.6.0). */
    public const SKIP_NO_REQUIREJS = 'no-requirejs';

    public const REASON_NO_REQUIREJS = 'no RequireJS on this theme';

    /**
     * The deploy's marker word for a theme or language no page is served on (Model/InUse); the deploy built
     * no bundles for it.
     */
    public const SKIP_NOT_IN_USE = 'not-in-use';

    public const REASON_NOT_IN_USE = 'not in use, not built';

    public const REASON_NOT_VERIFIED = 'not verified at deploy';

    /** Outside production mode: no readable dev-sources.json, so the context was not built in this mode. */
    public const REASON_NOT_DEV_BUILT = 'not built for this mode, run bin/magento rustpack:build';

    /** Outside production mode: a source file of a bundle (or a RequireJS file) changed after the build. */
    public const REASON_CHANGED = 'changed since rustpack:build: ';

    /** The version file below pub/static. */
    public const VERSION_FILE = 'deployed_version.txt';

    /** Written by a developer-mode build next to the manifest: every file the build examined. */
    public const DEV_SOURCES_FILE = 'dev-sources.json';

    /** Written at deploy next to a storefront manifest that passed the full check. */
    public const STAMP_FILE = 'verified.json';

    /**
     * The admin behaviour features (rustpack 0.5.0; `grid_rows_early` 0.7.0), each its own switch
     * `rustpack/admin/<name>`, default on.
     */
    public const TRANSFORMS = ['template_guard', 'grid_data_once', 'grid_rows_early', 'pagebuilder_on_open'];

    /** Bundle ids, file names and paths allowed into the page. */
    public const NAME_PATTERN = '#^[A-Za-z0-9_][A-Za-z0-9_.-]*(/[A-Za-z0-9_.-]+)*$#';

    /** Module ids allowed into the page: a name, or one plugin resource (`text!<name>`, template pack). */
    public const ID_PATTERN = '#^(?:[A-Za-z0-9_][A-Za-z0-9_.-]*(?:/[A-Za-z0-9_.-]+)*!)?'
        . '[A-Za-z0-9_][A-Za-z0-9_.-]*(?:/[A-Za-z0-9_.-]+)*\z#';

    /** A context, `<area>/<Vendor>/<theme>/<locale>`, as a pattern part: area, vendor, theme, locale. */
    public const CONTEXT_PARTS = '(adminhtml|frontend)/([A-Za-z0-9_]+)/([A-Za-z0-9_.-]+)'
        . '/([A-Za-z]{2,3}_[A-Za-z0-9]{2,4})';

    /** A whole context and nothing else; the first group is its area. */
    public const CONTEXT_PATTERN = '#^' . self::CONTEXT_PARTS . '\z#';

    /**
     * The cache tag of every entry that holds the result of a check (here and in Model/StorefrontPage):
     * a build removes them all, because it changes the files they were made from.
     */
    public const CACHE_TAG = 'STOREFRAME_RUSTPACK_CHECK';

    private const CACHE_PREFIX = 'storeframe_rustpack_';
    private const CACHE_LIFETIME = 86400;

    /** @var array<string, array<string, mixed>> */
    private array $memo = [];

    /**
     * Outside production mode: the check of each context made in this request (`context`).
     *
     * @var array<string, array<string, mixed>>
     */
    private array $devMemo = [];

    /**
     * File identity (device, inode, size, change times) => sha256, while the deploy stamps.
     *
     * @var array<string, string>
     */
    private array $hashed = [];

    /**
     * True while `stamp()` runs: the files were written a moment ago by this deploy.
     *
     * @var bool
     */
    private bool $atDeploy = false;

    /**
     * @param ScopeConfigInterface $scopeConfig
     * @param State $appState
     * @param Filesystem $filesystem
     * @param VersionStorage $versionStorage
     * @param CacheInterface $cache
     */
    public function __construct(
        private readonly ScopeConfigInterface $scopeConfig,
        private readonly State $appState,
        private readonly Filesystem $filesystem,
        private readonly VersionStorage $versionStorage,
        private readonly CacheInterface $cache
    ) {
    }

    /**
     * The admin master switch.
     *
     * @return bool
     */
    public function isAdminEnabled(): bool
    {
        return $this->scopeConfig->isSetFlag(self::XML_ADMIN_ENABLED);
    }

    /**
     * The storefront switch of a store view (the current one when null).
     *
     * @param int|string|null $store
     * @return bool
     */
    public function isStorefrontEnabled($store = null): bool
    {
        return $this->scopeConfig->isSetFlag(self::XML_STOREFRONT_ENABLED, ScopeInterface::SCOPE_STORE, $store);
    }

    /**
     * Whether the static content deploy builds storefront bundles (default scope).
     *
     * @return bool
     */
    public function storefrontBuildSwitch(): bool
    {
        return $this->scopeConfig->isSetFlag(self::XML_STOREFRONT_BUILD);
    }

    /**
     * Layout handles whose pages get no bundles on a store view (the current one when null).
     *
     * @param int|string|null $store
     * @return string[]
     */
    public function excludedHandles($store = null): array
    {
        $raw = (string) $this->scopeConfig->getValue(
            self::XML_STOREFRONT_EXCLUDE,
            ScopeInterface::SCOPE_STORE,
            $store
        );
        $names = preg_split('/[\s,]+/', $raw, -1, PREG_SPLIT_NO_EMPTY) ?: [];
        return array_values(array_unique(array_filter(
            $names,
            static fn(string $n): bool => preg_match(self::NAME_PATTERN, $n) === 1
        )));
    }

    /**
     * The loading-order switch as set, whatever the master switch says.
     *
     * @return bool
     */
    public function paintFirstSwitch(): bool
    {
        return $this->scopeConfig->isSetFlag(self::XML_PAINT_FIRST);
    }

    /**
     * True when the loading-order rule acts now: rustpack enabled (the master switch) and its switch on.
     *
     * @return bool
     */
    public function isPaintFirstEnabled(): bool
    {
        return $this->isAdminEnabled() && $this->paintFirstSwitch();
    }

    /**
     * The prerender switch as set, whatever the master switch says.
     *
     * @return bool
     */
    public function prerenderSwitch(): bool
    {
        return $this->scopeConfig->isSetFlag(self::XML_PRERENDER);
    }

    /**
     * True when the next page is prepared ahead of the click and the guard acts now.
     *
     * Rustpack enabled (the master switch) and its switch on.
     *
     * @return bool
     */
    public function isPrerenderEnabled(): bool
    {
        return $this->isAdminEnabled() && $this->prerenderSwitch();
    }

    /**
     * The behaviour feature switches (default scope), name => on.
     *
     * @return array<string, bool>
     */
    public function switches(): array
    {
        $on = [];
        foreach (self::TRANSFORMS as $name) {
            $on[$name] = $this->scopeConfig->isSetFlag('rustpack/admin/' . $name);
        }
        return $on;
    }

    /**
     * Whether feature `$name` acts now.
     *
     * True when rustpack is enabled (the master switch), feature `$name` is switched on now and the
     * checked manifest `$check` says the deploy applied it.
     *
     * @param array<string,mixed> $check
     * @param string $name
     * @return bool
     */
    public function transformActive(array $check, string $name): bool
    {
        return $this->isAdminEnabled()
            && !empty($check['ok']) && !empty($check['transforms'][$name]['applied'])
            && !empty($this->switches()[$name]);
    }

    /**
     * Manifest keys of bundles that are not used until the next deploy.
     *
     * Manifest keys (`core` or a handle) whose bundle holds code of a feature the deploy applied but
     * that is switched off now: such a bundle is not used until the next deploy.
     *
     * @param array<string,mixed> $check
     * @return string[]
     */
    public function staleBundles(array $check): array
    {
        $on = $this->switches();
        $keys = [];
        foreach ((array) ($check['transforms'] ?? []) as $name => $t) {
            if (!empty($t['applied']) && empty($on[$name])) {
                array_push($keys, ...$t['bundles']);
            }
        }
        return array_values(array_unique($keys));
    }

    /**
     * True outside production mode (developer or default mode).
     *
     * Then a context is checked against its source files on every request and never cached; an
     * unreadable mode counts as production.
     *
     * @return bool
     */
    public function developerMode(): bool
    {
        try {
            return $this->appState->getMode() !== State::MODE_PRODUCTION;
        } catch (\Throwable) {
            return false;
        }
    }

    /**
     * Outside production mode, writes pub/static/deployed_version.txt when it is missing.
     *
     * The file holds a timestamp; an existing file is never changed. Returns the deploy version, an
     * empty string when there is none.
     *
     * @return string
     */
    public function ensureDeployedVersion(): string
    {
        $version = $this->deployedVersion();
        if ($version !== '' || !$this->developerMode()) {
            return $version;
        }
        $static = $this->filesystem->getDirectoryWrite(DirectoryList::STATIC_VIEW);
        if (!$static->isExist(self::VERSION_FILE)) {
            $static->writeFile(self::VERSION_FILE, (string) time());
        }
        return $this->deployedVersion();
    }

    /**
     * Settings rustpack depends on; null when all hold.
     *
     * @return string|null
     */
    public function settingsProblem(): ?string
    {
        if ($this->scopeConfig->isSetFlag('dev/js/enable_js_bundling')) {
            return 'dev/js/enable_js_bundling is on';
        }
        if ($this->scopeConfig->isSetFlag('dev/js/merge_files')) {
            return 'dev/js/merge_files is on';
        }
        if (!$this->scopeConfig->isSetFlag('dev/static/sign')) {
            return 'dev/static/sign is off';
        }
        return null;
    }

    /**
     * Settings rustpack depends on for a storefront page; null when all hold.
     *
     * The same settings for a storefront page: JS bundling and JS merging are store-view settings,
     * so they are read for the store view being served (the current one when null).
     *
     * @param int|string|null $store
     * @return string|null
     */
    public function storefrontSettingsProblem($store = null): ?string
    {
        if ($this->scopeConfig->isSetFlag('dev/js/enable_js_bundling', ScopeInterface::SCOPE_STORE, $store)) {
            return 'dev/js/enable_js_bundling is on';
        }
        if ($this->scopeConfig->isSetFlag('dev/js/merge_files', ScopeInterface::SCOPE_STORE, $store)) {
            return 'dev/js/merge_files is on';
        }
        if (!$this->scopeConfig->isSetFlag('dev/static/sign')) {
            return 'dev/static/sign is off';
        }
        return null;
    }

    /**
     * Deploy time, storefront: checks the context in full (every file's sha256) and, when it
     * holds, writes `rustpack/verified.json` next to the manifest: the deploy version and the
     * manifest's own sha256. A storefront request then trusts that stamp and hashes no bundle.
     *
     * @param string $context
     * @return bool
     */
    public function stamp(string $context): bool
    {
        $version = $this->deployedVersion();
        $this->atDeploy = true;
        try {
            $ok = !empty($this->compute($context, $version)['ok']);
        } finally {
            $this->atDeploy = false;
        }
        if (!$ok) {
            return false;
        }
        $manifest = $this->filesystem->getDirectoryRead(DirectoryList::STATIC_VIEW)
            ->getAbsolutePath($context . '/rustpack/manifest.json');
        $this->filesystem->getDirectoryWrite(DirectoryList::STATIC_VIEW)->writeFile(
            $context . '/rustpack/' . self::STAMP_FILE,
            (string) json_encode([
                'deployed_version' => $version,
                'manifest_sha256' => (string) hash_file('sha256', $manifest)
            ])
        );
        return true;
    }

    /**
     * True when the deploy verified this context and its manifest is still the one it verified.
     *
     * @param string $context
     * @return bool
     */
    public function stamped(string $context): bool
    {
        $dir = $this->filesystem->getDirectoryRead(DirectoryList::STATIC_VIEW)->getAbsolutePath($context . '/rustpack');
        $stamp = is_file($dir . '/' . self::STAMP_FILE)
            ? json_decode((string) file_get_contents($dir . '/' . self::STAMP_FILE), true)
            : null;
        return is_array($stamp) && is_file($dir . '/manifest.json')
            && (string) ($stamp['deployed_version'] ?? '') === $this->deployedVersion()
            && $this->deployedVersion() !== ''
            && is_string($stamp['manifest_sha256'] ?? null)
            && hash_equals($stamp['manifest_sha256'], (string) hash_file('sha256', $dir . '/manifest.json'));
    }

    /**
     * The checked manifest of a storefront context as `context()` gives it, without hashing any
     * bundle: it must carry the deploy's stamp, and every listed file must exist. Not cached here
     * (Model/StorefrontPage caches the small parts a request needs). Outside production mode the
     * check of `context()` for that mode instead (no stamp, no bundle hashed).
     *
     * @param string $context
     * @return array<string, mixed>
     */
    public function verifiedContext(string $context): array
    {
        if ($this->developerMode()) {
            return $this->context($context);
        }
        if (!$this->stamped($context)) {
            $plain = $this->filesystem->getDirectoryRead(DirectoryList::STATIC_VIEW)
                ->getAbsolutePath($context . '/rustpack');
            if (!is_file($plain . '/manifest.json')) {
                return $this->compute($context, $this->deployedVersion());
            }
            return ['ok' => false, 'reason' => self::REASON_NOT_VERIFIED];
        }
        return $this->compute($context, $this->deployedVersion(), false);
    }

    /**
     * The deploy version from the version storage, trimmed; an empty string when it cannot be loaded.
     *
     * @return string
     */
    public function deployedVersion(): string
    {
        try {
            return trim((string) $this->versionStorage->load());
        } catch (\Throwable) {
            return '';
        }
    }

    /**
     * The checked manifest of `<area>/<Vendor>/<theme>/<locale>`:
     *
     * ['ok' => true, 'requirejs' => the RequireJS file below the context, 'fallback' => whether fallback.js
     * is deployed there, 'core' => bundle, 'handles' => [handle => bundle], 'features' => [flag => bool],
     * 'index' => bool, 'transforms' => [name => ['on', 'applied', 'bundles' => keys, 'reason']]] with
     * bundle = ['id' => 'rustpack/<file without .js>', 'file' => the name
     * RequireJS requests (.min.js when minify is on), 'modules' => [...], 'paths' => [id => path]],
     * or ['ok' => false, 'reason' => '...'].
     * Outside production mode never cached: with `$useCache` (a page request) no bundle is hashed and
     * the check is made once per request (kept in this object, `forget()`), without it
     * (rustpack:status) it is made again and every bundle is hashed; the source files and RequireJS
     * files are always checked.
     *
     * @param string $context
     * @param bool $useCache
     * @return array<string, mixed>
     */
    public function context(string $context, bool $useCache = true): array
    {
        $version = $this->deployedVersion();
        if ($this->developerMode()) {
            $key = $context . '|' . $version;
            if ($useCache && isset($this->devMemo[$key])) {
                return $this->devMemo[$key];
            }
            return $this->devMemo[$key] = $this->compute($context, $version, !$useCache, true);
        }
        $key = self::CACHE_PREFIX . hash('sha256', $context . '|' . $version);
        if ($useCache && isset($this->memo[$key])) {
            return $this->memo[$key];
        }
        if ($useCache) {
            // the cache answers false for a miss, whatever its interface documents
            $cached = (string) $this->cache->load($key);
            if ($cached !== '') {
                $data = json_decode($cached, true);
                if (is_array($data)) {
                    return $this->memo[$key] = $data;
                }
            }
        }
        $data = $this->compute($context, $version);
        $this->memo[$key] = $data;
        $this->cache->save((string) json_encode($data), $key, [self::CACHE_TAG], self::CACHE_LIFETIME);
        return $data;
    }

    /**
     * Removes every cached check result of every context.
     *
     * Also those Model/StorefrontPage keeps. A build calls it after it wrote or removed bundles: a
     * result cached before, a failure above all, would otherwise stay for its lifetime while the
     * files say something else.
     *
     * @return void
     */
    public function invalidate(): void
    {
        $this->memo = [];
        $this->devMemo = [];
        $this->cache->clean([self::CACHE_TAG]);
    }

    /**
     * Outside production mode: forgets the checks made so far, as a new request would.
     *
     * A build calls it before it asks which contexts are ready.
     *
     * @return void
     */
    public function forget(): void
    {
        $this->devMemo = [];
    }

    /**
     * Outside production mode: the files listed in a context's dev-sources.json; null when it is
     * missing or unreadable.
     *
     * @param string $context
     * @return array<int, mixed>|null
     */
    public function devSources(string $context): ?array
    {
        $file = $this->filesystem->getDirectoryRead(DirectoryList::STATIC_VIEW)
            ->getAbsolutePath($context . '/rustpack/' . self::DEV_SOURCES_FILE);
        $data = is_file($file) ? json_decode((string) file_get_contents($file), true) : null;
        if (!is_array($data) || ($data['format'] ?? null) !== Binary::MANIFEST_FORMAT
            || !is_array($data['files'] ?? null) || !array_is_list($data['files'])
        ) {
            return null;
        }
        return $data['files'];
    }

    /**
     * Outside production mode: the first listed file that changed since the build.
     *
     * `$files` as `devSources()` gives them. Its path below the context folder; null when none did.
     * A file changed when it is missing, when its size or modification time differ from the list, or
     * when it was modified in the same second as the manifest or later (an edit of the same size in
     * the build's own second). Stat only, each path once: the path in pub/static is a link to the
     * source, and stat follows it.
     *
     * @param string $context
     * @param array<int, mixed> $files
     * @return string|null
     */
    public function changedSource(string $context, array $files): ?string
    {
        $base = $this->filesystem->getDirectoryRead(DirectoryList::STATIC_VIEW)->getAbsolutePath($context);
        clearstatcache();
        $built = $this->statFile($base . '/rustpack/manifest.json');
        $seen = [];
        foreach ($files as $source) {
            $path = is_array($source) ? ($source['path'] ?? null) : null;
            if (!is_string($path) || !preg_match(self::NAME_PATTERN, $path) || str_contains($path, '..')) {
                return is_string($path) ? $path : '?';
            }
            if (isset($seen[$path])) {
                continue;
            }
            $seen[$path] = true;
            $stat = $this->statFile($base . '/' . $path);
            if (!is_array($stat) || !is_int($source['size'] ?? null) || !is_int($source['mtime'] ?? null)
                || $stat['size'] !== $source['size'] || $stat['mtime'] !== $source['mtime']
                || !is_array($built) || $stat['mtime'] >= $built['mtime']
            ) {
                return $path;
            }
        }
        return null;
    }

    /**
     * `stat()` of a file, following links; false when it is missing. One call per file and check.
     *
     * @param string $file
     * @return array<int|string, int>|false
     */
    protected function statFile(string $file): array|false
    {
        // phpcs:ignore Generic.PHP.NoSilencedErrors -- a missing file is an answer, not an error
        return @stat($file);
    }

    /**
     * The sha256 of a file, for the deploy's own check of what it just built. The two names of a
     * bundle, and the same bundle in every language folder, are one file on disk (hardlinks): the
     * deploy reads and hashes it once. A check made for a page request never uses this.
     *
     * @param string $file
     * @return string
     */
    private function sha256(string $file): string
    {
        $stat = is_file($file) ? stat($file) : false;
        $key = is_array($stat) && $stat['ino'] > 0
            ? $stat['dev'] . ':' . $stat['ino'] . ':' . $stat['size'] . ':' . $stat['mtime'] . ':' . $stat['ctime']
            : null;
        if ($key !== null && isset($this->hashed[$key])) {
            return $this->hashed[$key];
        }
        $sha = (string) hash_file('sha256', $file);
        if ($key !== null) {
            $this->hashed[$key] = $sha;
        }
        return $sha;
    }

    /**
     * Checks the manifest of a context; with `$hash` false no bundle's sha256 is compared. With `$dev`
     * (outside production mode) the context must have its dev-sources.json and none of the files it
     * lists may have changed, and the RequireJS files are compared by content whatever `$hash` says.
     *
     * @param string $context
     * @param string $version
     * @param bool $hash
     * @param bool $dev
     * @return array<string, mixed>
     */
    private function compute(string $context, string $version, bool $hash = true, bool $dev = false): array
    {
        $same = fn(string $sha, string $file): bool => !$hash
            || hash_equals($sha, $this->atDeploy ? $this->sha256($file) : (string) hash_file('sha256', $file));
        $fail = static fn(string $reason): array => ['ok' => false, 'reason' => $reason];
        if ($version === '') {
            return $fail('pub/static/deployed_version.txt missing');
        }
        $static = $this->filesystem->getDirectoryRead(DirectoryList::STATIC_VIEW);
        $dir = $static->getAbsolutePath($context . '/rustpack');
        $manifestFile = $dir . '/manifest.json';
        if (!is_file($manifestFile)) {
            $skip = is_file($dir . '/skip.json')
                ? json_decode((string) file_get_contents($dir . '/skip.json'), true)
                : null;
            if (is_array($skip) && (string) ($skip['deployed_version'] ?? '') === $version) {
                if (($skip['reason'] ?? null) === self::SKIP_NO_REQUIREJS) {
                    return $fail(self::REASON_NO_REQUIREJS);
                }
                if (($skip['reason'] ?? null) === self::SKIP_NOT_IN_USE) {
                    return $fail(self::REASON_NOT_IN_USE);
                }
            }
            return $fail('no manifest for ' . $context);
        }
        $m = json_decode((string) file_get_contents($manifestFile), true);
        if (!is_array($m)) {
            return $fail('manifest unreadable');
        }
        if (($m['format'] ?? null) !== Binary::MANIFEST_FORMAT) {
            return $fail('manifest format ' . json_encode($m['format'] ?? null) . ' unknown');
        }
        if ((string) ($m['deployed_version'] ?? '') !== $version) {
            return $fail(sprintf(
                'manifest deploy version %s != deployed_version.txt %s',
                (string) ($m['deployed_version'] ?? ''),
                $version
            ));
        }
        $rjs = $m['requirejs'] ?? null;
        if (!is_array($rjs) || !is_string($rjs['file'] ?? null) || !is_string($rjs['sha256'] ?? null)) {
            return $fail('manifest has no requirejs entry');
        }
        $rjsPath = $static->getAbsolutePath($context . '/' . $rjs['file']);
        if ($dev) {
            $sources = $this->devSources($context);
            if ($sources === null) {
                return $fail(self::REASON_NOT_DEV_BUILT);
            }
            // Magento rewrites the RequireJS configuration on every page in developer mode: compare content
            foreach ([$rjs, ...array_values((array) ($m['inputs'] ?? []))] as $input) {
                $file = is_array($input) ? ($input['file'] ?? null) : null;
                if (!is_string($file) || !is_string($input['sha256'] ?? null)
                    || !preg_match(self::NAME_PATTERN, $file) || str_contains($file, '..')
                ) {
                    return $fail('manifest has a malformed RequireJS entry');
                }
                $path = $static->getAbsolutePath($context . '/' . $file);
                if (!is_file($path) || !hash_equals($input['sha256'], (string) hash_file('sha256', $path))) {
                    return $fail(self::REASON_CHANGED . $file);
                }
            }
            $changed = $this->changedSource($context, $sources);
            if ($changed !== null) {
                return $fail(self::REASON_CHANGED . $changed);
            }
        } elseif (!is_file($rjsPath) || !$same($rjs['sha256'], $rjsPath)) {
            return $fail('served ' . $rjs['file'] . ' differs from the manifest');
        }
        $entries = ['core' => $m['core'] ?? null];
        foreach ((array) ($m['handles'] ?? []) as $h => $e) {
            $entries['h:' . $h] = $e;
        }
        $minify = str_ends_with($rjs['file'], '.min.js');
        $features = array_map('boolval', array_filter((array) ($m['features'] ?? []), 'is_bool'));
        $transforms = [];
        foreach (self::TRANSFORMS as $name) {
            $t = $m['transforms'][$name] ?? null;
            if (!is_array($t)) {
                continue;
            }
            $keys = array_values(array_filter((array) ($t['bundles'] ?? []), 'is_string'));
            foreach ($keys as $k) {
                if ($k !== 'core' && !isset($m['handles'][$k])) {
                    return $fail('manifest transform ' . $name . ' names an unknown bundle');
                }
            }
            $transforms[$name] = ['on' => ($t['on'] ?? false) === true, 'applied' => ($t['applied'] ?? false) === true,
                'bundles' => $keys, 'reason' => is_string($t['reason'] ?? null) ? $t['reason'] : null];
        }
        $fallback = 'Storeframe_Rustpack/js/fallback' . ($minify ? '.min.js' : '.js');
        $out = ['ok' => true, 'context' => $context, 'version' => $version, 'requirejs' => $rjs['file'],
            'fallback' => is_file($static->getAbsolutePath($context . '/' . $fallback)), 'core' => null,
            'handles' => [],
            'features' => $features, 'index' => is_file($dir . '/index.json'), 'transforms' => $transforms];
        foreach ($entries as $k => $e) {
            if (!is_array($e) || !is_string($e['file'] ?? null) || !str_ends_with($e['file'], '.js')
                || !is_string($e['sha256'] ?? null)
            ) {
                return $fail('manifest entry ' . $k . ' malformed');
            }
            foreach ([$e['file'], (string) ($e['min_file'] ?? '')] as $f) {
                if ($f === '' || str_contains($f, '/') || !preg_match(self::NAME_PATTERN, $f)) {
                    return $fail('bad file name in ' . $k);
                }
                $p = $dir . '/' . $f;
                if (!is_file($p) || !$same($e['sha256'], $p)) {
                    return $fail($f . ' missing or sha256 differs');
                }
                // nginx serves <name>.br in place of <name> to browsers that accept brotli
                if (isset($e['br_sha256']) && (!is_string($e['br_sha256'])
                    || !is_file($p . '.br') || !$same($e['br_sha256'], $p . '.br'))
                ) {
                    return $fail($f . '.br missing or sha256 differs');
                }
            }
            $bundle = [
                'id' => 'rustpack/' . substr($e['file'], 0, -3),
                'file' => $minify ? (string) $e['min_file'] : $e['file'],
                'modules' => array_values(array_filter((array) ($e['modules'] ?? []), 'is_string')),
                'paths' => array_filter((array) ($e['paths'] ?? []), 'is_string'),
            ];
            if ($k === 'core') {
                $out['core'] = $bundle;
            } else {
                $out['handles'][substr($k, 2)] = $bundle;
            }
        }
        return $out;
    }
}
