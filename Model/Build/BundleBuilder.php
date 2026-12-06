<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Model\Build;

use Magento\Csp\Model\SubresourceIntegrity\HashGenerator;
use Magento\Csp\Model\SubresourceIntegrityFactory;
use Magento\Csp\Model\SubresourceIntegrityRepositoryPool;
use Magento\Deploy\Console\DeployStaticOptions as Options;
use Magento\Framework\App\Filesystem\DirectoryList;
use Magento\Framework\Filesystem;
use Psr\Log\LoggerInterface;
use Storeframe\Rustpack\Model\Binary;
use Storeframe\Rustpack\Model\InUse;
use Storeframe\Rustpack\Model\SelfCheck;
use Storeframe\Rustpack\Model\StepBack;
use Symfony\Component\Console\Output\ConsoleOutput;
use Symfony\Component\Console\Output\OutputInterface;

/**
 * The rustpack build: builds the bundles of the deployed admin and storefront themes and adds their
 * hashes to Magento_Csp's subresource-integrity store. Never fails the deploy. Started after Magento's static
 * content deploy by Plugin/BuildBundles.php, and by `rustpack:build` (Console/Command/Build.php)
 * when another tool than Magento deployed the static content, so that the plugin never ran.
 * Only themes and languages in use are built (Model/InUse); the others get a marker that makes
 * `rustpack:status` say "not in use, not built", and their pages load the normal way. When what is
 * in use is not known, or `rustpack/build/unused` is on, everything deployed is built.
 * The behaviour feature switches are read here, from the shop's merged configuration, and handed
 * to the binary as RUSTPACK_SWITCHES in its own environment (the binary reads no database); the
 * environment of this process is not changed.
 * Storefront themes are built the same way, after the admin ones, only while the switch
 * `rustpack/storefront/build` is on (default on). A theme whose pages do not load RequireJS gets
 * no bundles: the binary says so and leaves a marker instead of a manifest.
 * Outside production mode (developer or default mode) the build first writes
 * pub/static/deployed_version.txt when it is missing and fills pub/static with the source files of
 * the themes and languages in use (Model/Build/SourcePublisher), then runs the binary with
 * `--dev-symlinks`. A theme and language counts as built only while its bundles are ready (none of
 * their source files changed since), so `rustpack:build` builds again what an edit made out of date,
 * and clears the storefront step-backs of what it builds. Nothing is stamped in that mode.
 * A build that wrote or removed bundles ends by removing the cached check results
 * (SelfCheck::invalidate), in every mode: they were made from the files as they were before.
 */
class BundleBuilder
{
    private const ADMIN = 'adminhtml';
    private const STOREFRONT = 'frontend';

    /**
     * Constructor.
     *
     * @param Binary $binary
     * @param Filesystem $filesystem
     * @param HashGenerator $hashGenerator
     * @param SubresourceIntegrityFactory $integrityFactory
     * @param SubresourceIntegrityRepositoryPool $integrityRepositoryPool
     * @param LoggerInterface $logger
     * @param SelfCheck $selfCheck
     * @param InUse $inUse
     * @param SourcePublisher $sourcePublisher
     * @param StepBack $stepBack
     */
    public function __construct(
        private readonly Binary $binary,
        private readonly Filesystem $filesystem,
        private readonly HashGenerator $hashGenerator,
        private readonly SubresourceIntegrityFactory $integrityFactory,
        private readonly SubresourceIntegrityRepositoryPool $integrityRepositoryPool,
        private readonly LoggerInterface $logger,
        private readonly SelfCheck $selfCheck,
        private readonly InUse $inUse,
        private readonly SourcePublisher $sourcePublisher,
        private readonly StepBack $stepBack
    ) {
    }

    /** @var array<string, string> file identity => integrity hash, for this deploy */
    private array $integrityOf = [];

    /**
     * Leave alone every theme and language that already has this deploy's bundles or marker.
     *
     * @var bool
     */
    private bool $onlyMissing = false;

    /**
     * The behaviour feature switches of this build, as handed to the binary (`name=1,name=0`).
     *
     * @var string|null
     */
    private ?string $switches = null;

    /**
     * Where this build writes what it says besides the log: the output of `rustpack:build`, or null.
     *
     * @var OutputInterface|null
     */
    private ?OutputInterface $output = null;

    /**
     * True while this build runs outside production mode.
     *
     * @var bool
     */
    private bool $developer = false;

    /**
     * True once this build reported an error.
     *
     * @var bool
     */
    private bool $failed = false;

    /**
     * True once this build wrote or removed the bundles or the marker of a theme and language.
     *
     * @var bool
     */
    private bool $changed = false;

    /**
     * The console of the process, for a build without an output of its own.
     *
     * @var OutputInterface|null
     */
    private ?OutputInterface $console = null;

    /**
     * The build itself. `$options` are those of the static content deploy command (an empty list:
     * everything deployed). With `$onlyMissing` a theme and language that already has the bundles
     * or the marker of this deploy is left alone, so a second start costs nothing. With `$output`
     * (a command's output) what the build says goes there besides the log, instead of to the console
     * of the process. Never throws. False when the build reported an error.
     *
     * @param array<string,mixed> $options
     * @param bool $onlyMissing
     * @param OutputInterface|null $output
     * @return bool
     */
    public function build(array $options, bool $onlyMissing = false, ?OutputInterface $output = null): bool
    {
        $this->onlyMissing = $onlyMissing;
        $this->output = $output;
        $this->failed = false;
        $this->changed = false;
        try {
            // outside production mode a check made before this build may be out of date now
            $this->selfCheck->forget();
            $this->run($options);
        } catch (\Throwable $e) {
            $this->say('rustpack: failed, no bundles: ' . $e->getMessage(), true);
        } finally {
            $this->forgetChecks();
            $this->onlyMissing = false;
            $this->switches = null;
            $this->output = null;
            $this->developer = false;
        }
        return !$this->failed;
    }

    /**
     * Removes the cached check results when this build changed the files they were made from.
     *
     * Without it a failure cached before the build would keep pages on normal loading for the
     * lifetime of the cache entry, while `rustpack:status` (which checks the files) says ready.
     *
     * @return void
     */
    private function forgetChecks(): void
    {
        if (!$this->changed) {
            return;
        }
        try {
            $this->selfCheck->invalidate();
        } catch (\Throwable $e) {
            $this->say('rustpack: cached check results not removed: ' . $e->getMessage(), true);
        }
    }

    /**
     * Builds the bundles of every area the deploy options select.
     *
     * @param array<string,mixed> $options
     * @return void
     */
    private function run(array $options): void
    {
        if (!empty($options[Options::REFRESH_CONTENT_VERSION_ONLY])) {
            return;
        }
        if (($options[Options::NO_JAVASCRIPT] ?? false) === true) {
            $this->say('rustpack: --no-javascript, nothing built');
            return;
        }
        if (!empty($options[Options::DRY_RUN])) {
            return;
        }
        $areas = [];
        foreach ([self::ADMIN, self::STOREFRONT] as $area) {
            if ($this->allowed(
                $area,
                (array) ($options[Options::AREA] ?? ['all']),
                (array) ($options[Options::EXCLUDE_AREA] ?? ['none'])
            )) {
                $areas[] = $area;
            }
        }
        if (in_array(self::STOREFRONT, $areas, true) && !$this->storefrontBuild()) {
            $areas = array_values(array_diff($areas, [self::STOREFRONT]));
        }
        if (!$areas) {
            return;
        }
        $problem = $this->binary->problem();
        if ($problem !== null) {
            $this->say('rustpack: ' . $problem . '; nothing built', true);
            return;
        }
        $this->developer = $this->selfCheck->developerMode();
        if ($this->developer && !$this->prepareDeveloperMode()) {
            return;
        }
        $static = $this->filesystem->getDirectoryRead(DirectoryList::STATIC_VIEW);
        $root = $this->filesystem->getDirectoryRead(DirectoryList::ROOT)->getAbsolutePath();
        $root = rtrim($root, '/');
        $languages = array_merge(
            (array) ($options[Options::LANGUAGES_ARGUMENT] ?? []),
            (array) ($options[Options::LANGUAGE] ?? [])
        );
        $languages = array_values(
            array_filter($languages, static fn($l) => is_string($l) && $l !== '' && $l !== 'all')
        );
        $threads = max(1, min(4, (int) ($options[Options::JOBS_AMOUNT] ?? 2)));
        $previous = $this->previousStatic($root);
        $this->switches = $this->readSwitches();
        foreach ($areas as $area) {
            if ($this->developer) {
                $this->publishSources($area);
            }
            $this->buildArea(
                $area,
                $static->getAbsolutePath($area),
                $root,
                $languages,
                $threads,
                $previous,
                $options
            );
        }
    }

    /**
     * Outside production mode: the deploy version file, written when missing.
     *
     * An existing one is kept. False when there is no version, so nothing can be built.
     *
     * @return bool
     */
    private function prepareDeveloperMode(): bool
    {
        $this->say('rustpack: developer or default mode: source files are linked into pub/static and followed');
        try {
            $version = $this->selfCheck->ensureDeployedVersion();
        } catch (\Throwable $e) {
            $version = '';
            $this->say('rustpack: ' . SelfCheck::VERSION_FILE . ' not written: ' . $e->getMessage(), true);
        }
        if ($version === '') {
            $this->say('rustpack: pub/static/' . SelfCheck::VERSION_FILE . ' missing or empty; nothing built', true);
            return false;
        }
        return true;
    }

    /**
     * Outside production mode: puts the source files of the area's themes and languages in pub/static.
     *
     * Only those in use. A failure leaves pub/static as it was; the build then uses what is there.
     *
     * @param string $area
     * @return void
     */
    private function publishSources(string $area): void
    {
        try {
            foreach ($this->sourcePublisher->publish($area) as $context => $done) {
                $this->say(sprintf(
                    'rustpack: %s: %d source files in pub/static%s',
                    $context,
                    $done['files'],
                    $done['failed'] ? sprintf(', %d failed (see the log)', $done['failed']) : ''
                ));
            }
        } catch (\Throwable $e) {
            $this->say('rustpack: ' . $area . ': source files not put in place: ' . $e->getMessage(), true);
        }
    }

    /**
     * Whether storefront bundles are built at this deploy. Unreadable configuration counts as off.
     *
     * @return bool
     */
    private function storefrontBuild(): bool
    {
        try {
            $on = $this->selfCheck->storefrontBuildSwitch();
        } catch (\Throwable $e) {
            $this->say(
                'rustpack: storefront build switch unreadable, storefront not built: ' . $e->getMessage(),
                true
            );
            return false;
        }
        if (!$on) {
            $this->say('rustpack: storefront bundles not built (' . SelfCheck::XML_STOREFRONT_BUILD . ' is off)');
        }
        return $on;
    }

    /**
     * Builds the bundles of the deployed themes and languages of one area.
     *
     * @param string $area
     * @param string $areaDir
     * @param string $root
     * @param string[] $languages
     * @param int $threads
     * @param string|null $previous
     * @param array<string,mixed> $options
     * @return void
     */
    private function buildArea(
        string $area,
        string $areaDir,
        string $root,
        array $languages,
        int $threads,
        ?string $previous,
        array $options
    ): void {
        $total = microtime(true);
        /** @var array<string, string[]> $deployed theme => its deployed languages this deploy covers */
        $deployed = [];
        foreach ((array) glob($areaDir . '/*/*', GLOB_ONLYDIR) as $themeDir) {
            $theme = basename(dirname((string) $themeDir)) . '/' . basename((string) $themeDir);
            if (!$this->allowed(
                $theme,
                (array) ($options[Options::THEME] ?? ['all']),
                (array) ($options[Options::EXCLUDE_THEME] ?? ['none'])
            )) {
                continue;
            }
            $locales = [];
            foreach ((array) glob($themeDir . '/*', GLOB_ONLYDIR) as $localeDir) {
                $locale = basename((string) $localeDir);
                if ($languages && !in_array($locale, $languages, true)) {
                    continue;
                }
                if (!$this->allowed($locale, ['all'], (array) ($options[Options::EXCLUDE_LANGUAGE] ?? ['none']))) {
                    continue;
                }
                if (is_file($localeDir . '/requirejs-config.min.js') || is_file($localeDir . '/requirejs-config.js')) {
                    $locales[] = $locale;
                }
            }
            if ($locales) {
                $deployed[$theme] = $locales;
            }
        }
        if ($this->onlyMissing) {
            if (!$deployed) {
                return;
            }
            if (!$this->missing($area, $deployed)) {
                $this->say(sprintf('rustpack: %s: already built for this deploy, nothing to do', $area));
                return;
            }
        }
        // a theme or language named on the deploy command is built, in use or not
        $named = [
            'themes' => array_flip(
                array_diff(array_filter((array) ($options[Options::THEME] ?? []), 'is_string'), ['all'])
            ),
            'locales' => array_flip($languages),
        ];
        // what is in use is decided on everything deployed;
        // what already has an answer is dropped after that
        foreach ($this->missing($area, $this->inUseOnly($area, $deployed, $named)) as $theme => $locales) {
            $this->buildTheme($area, $root, $theme, $locales, $threads, $previous);
        }
        $this->say(sprintf(
            'rustpack: all %s themes done in %.1fs',
            $area === self::ADMIN ? 'admin' : 'storefront',
            microtime(true) - $total
        ));
    }

    /**
     * The part of `$deployed` that pages are served on. The rest gets the "not in use" marker and
     * one line in the log. Everything is kept when what is in use is not known, or when it names
     * none of the deployed themes or none of the deployed languages (then the answer cannot be right).
     *
     * @param string $area
     * @param array<string,string[]> $deployed theme => languages
     * @param array{themes:array<string,int>,locales:array<string,int>} $named themes and languages
     *        named on the deploy command, as keys
     * @return array<string, string[]>
     */
    private function inUseOnly(string $area, array $deployed, array $named): array
    {
        if (!$deployed) {
            return [];
        }
        $use = $this->inUse->of($area);
        if ($use === null) {
            $this->say(sprintf(
                'rustpack: %s: every deployed theme and language is built (%s)',
                $area,
                $this->inUse->why()
            ));
            return $deployed;
        }
        $build = [];
        $skipped = [];
        foreach ($deployed as $theme => $locales) {
            $used = $use['themes'] === null || isset($use['themes'][$theme]) || isset($named['themes'][$theme])
                ? array_values(array_filter(
                    $locales,
                    static fn(string $l): bool => isset($use['locales'][$l]) || isset($named['locales'][$l])
                ))
                : [];
            if ($used) {
                $build[$theme] = $used;
            }
            foreach (array_diff($locales, $used) as $locale) {
                // an answer this deploy already gave stays:
                // the deploy may have built it because it was named
                if (!$this->onlyMissing || !$this->answered($area . '/' . $theme . '/' . $locale)) {
                    $skipped[] = $theme . '/' . $locale;
                }
            }
        }
        if (!$build) {
            $this->say(sprintf(
                'rustpack: %s: every deployed theme and language is built (none of them is among those in use)',
                $area
            ));
            return $deployed;
        }
        $marked = 0;
        foreach ($skipped as $context) {
            $marked += $this->markNotInUse($area . '/' . $context) ? 1 : 0;
        }
        if ($skipped) {
            $this->say(sprintf(
                'rustpack: %s: not in use, not built (%d of %d marked): %s. '
                . 'Read from the database this deploy is connected to; set %s to 1 to build everything.',
                $area,
                $marked,
                count($skipped),
                implode(', ', $skipped),
                InUse::XML_BUILD_UNUSED
            ));
        }
        return $build;
    }

    /**
     * `$contexts` without the themes and languages that already have this deploy's answer.
     *
     * All of it when the build is not asked for what is missing only.
     *
     * @param string $area
     * @param array<string,string[]> $contexts theme => languages
     * @return array<string, string[]>
     */
    private function missing(string $area, array $contexts): array
    {
        if (!$this->onlyMissing) {
            return $contexts;
        }
        $left = [];
        foreach ($contexts as $theme => $locales) {
            $open = array_values(array_filter(
                $locales,
                fn(string $l): bool => !$this->answered($area . '/' . $theme . '/' . $l)
            ));
            if ($open) {
                $left[$theme] = $open;
            }
        }
        return $left;
    }

    /**
     * Whether `rustpack/` of a theme and language already holds this deploy's answer.
     *
     * True when `rustpack/` of this theme and language holds the manifest or the marker of the
     * deploy version that is deployed now. Whether its files are whole is the self-check's job.
     * Outside production mode: when its bundles are ready, or its theme loads no RequireJS.
     *
     * @param string $context
     * @return bool
     */
    private function answered(string $context): bool
    {
        $version = $this->selfCheck->deployedVersion();
        if ($version === '') {
            return false;
        }
        $dir = $this->filesystem->getDirectoryRead(DirectoryList::STATIC_VIEW)
            ->getAbsolutePath($context . '/rustpack');
        if ($this->developer) {
            // the version does not change in this mode: built means ready, or no RequireJS on the theme
            if (!empty($this->selfCheck->context($context)['ok'])) {
                return true;
            }
            $skip = is_file($dir . '/skip.json')
                ? json_decode((string) file_get_contents($dir . '/skip.json'), true)
                : null;
            return is_array($skip) && (string) ($skip['deployed_version'] ?? '') === $version
                && ($skip['reason'] ?? null) === SelfCheck::SKIP_NO_REQUIREJS;
        }
        foreach (['manifest.json', 'skip.json'] as $file) {
            $data = is_file($dir . '/' . $file)
                ? json_decode((string) file_get_contents($dir . '/' . $file), true)
                : null;
            if (is_array($data) && (string) ($data['deployed_version'] ?? '') === $version) {
                return true;
            }
        }
        return false;
    }

    /**
     * Replaces `rustpack/` of a theme and language that is not built by the marker
     * `rustpack:status` reads. A marker that cannot be written only changes what the status says.
     *
     * @param string $context
     * @return bool
     */
    private function markNotInUse(string $context): bool
    {
        $this->changed = true;
        try {
            $write = $this->filesystem->getDirectoryWrite(DirectoryList::STATIC_VIEW);
            $path = $context . '/rustpack';
            if ($write->isExist($path)) {
                $write->delete($path);
            }
            $write->create($path);
            $write->writeFile($path . '/skip.json', (string) json_encode([
                'format' => Binary::MANIFEST_FORMAT,
                'deployed_version' => $this->selfCheck->deployedVersion(),
                'reason' => SelfCheck::SKIP_NOT_IN_USE,
            ]));
            return true;
        } catch (\Throwable $e) {
            $this->logger->error('rustpack: could not mark ' . $context . ' as not in use: ' . $e->getMessage());
            return false;
        }
    }

    /**
     * Builds the bundles of one theme and saves their integrity hashes.
     *
     * @param string $area
     * @param string $root
     * @param string $theme
     * @param string[] $locales
     * @param int $threads
     * @param string|null $previous
     * @return void
     */
    private function buildTheme(
        string $area,
        string $root,
        string $theme,
        array $locales,
        int $threads,
        ?string $previous
    ): void {
        $this->changed = true;
        $r = $this->developer
            ? $this->binary->build($root, $area, $theme, $locales, $threads, $previous, $this->switches, true)
            : $this->binary->build($root, $area, $theme, $locales, $threads, $previous, $this->switches);
        if ($r['exit'] !== 0) {
            $this->removeOutput($area, $theme, $locales);
            $this->say(sprintf(
                'rustpack: %s/%s build failed (exit %d, %.1fs), no bundles: %s',
                $area,
                $theme,
                $r['exit'],
                $r['seconds'],
                trim(substr($r['stderr'], 0, 2000))
            ), true);
            return;
        }
        foreach (explode("\n", trim($r['stdout'])) as $line) {
            $this->say('rustpack: ' . $line);
        }
        try {
            $count = $this->saveIntegrity($area, $theme, $locales);
        } catch (\Throwable $e) {
            $this->removeOutput($area, $theme, $locales);
            $this->say('rustpack: ' . $theme . ' SRI save failed, bundles removed: ' . $e->getMessage(), true);
            return;
        }
        $this->say(sprintf(
            'rustpack: %s/%s %d locale(s) in %.1fs, %d SRI hashes saved',
            $area,
            $theme,
            count($locales),
            $r['seconds'],
            $count
        ));
        if ($this->developer) {
            $this->afterDeveloperBuild($area, $theme, $locales);
            return;
        }
        if ($area === self::STOREFRONT) {
            // the full file check happens here, at deploy, so that no storefront request has to do it
            $verified = 0;
            foreach ($locales as $locale) {
                try {
                    $verified += $this->selfCheck->stamp($area . '/' . $theme . '/' . $locale) ? 1 : 0;
                } catch (\Throwable $e) {
                    $this->say(
                        'rustpack: ' . $area . '/' . $theme . '/' . $locale . ' not verified: ' . $e->getMessage(),
                        true
                    );
                }
            }
            $this->say(sprintf(
                'rustpack: %s/%s %d of %d locale(s) verified for storefront pages',
                $area,
                $theme,
                $verified,
                count($locales)
            ));
        }
    }

    /**
     * Outside production mode, after a theme was built: clears its storefront step-backs.
     *
     * Per language; then says how many are ready (the full check, as `rustpack:status` makes it).
     *
     * @param string $area
     * @param string $theme
     * @param string[] $locales
     * @return void
     */
    private function afterDeveloperBuild(string $area, string $theme, array $locales): void
    {
        $ready = 0;
        foreach ($locales as $locale) {
            $context = $area . '/' . $theme . '/' . $locale;
            try {
                if ($area === self::STOREFRONT) {
                    $this->stepBack->clear($context);
                }
                $check = $this->selfCheck->context($context, false);
                if (!empty($check['ok'])) {
                    $ready++;
                } elseif (($check['reason'] ?? null) !== SelfCheck::REASON_NO_REQUIREJS) {
                    $this->say('rustpack: ' . $context . ' not ready: ' . (string) ($check['reason'] ?? '?'), true);
                }
            } catch (\Throwable $e) {
                $this->say('rustpack: ' . $context . ' not checked: ' . $e->getMessage(), true);
            }
        }
        $this->say(sprintf('rustpack: %s/%s %d of %d locale(s) ready', $area, $theme, $ready, count($locales)));
    }

    /**
     * The behaviour feature switches for the binary's environment, `name=1,name=0`.
     *
     * When the configuration cannot be read every feature is off for this build.
     *
     * @return string
     */
    private function readSwitches(): string
    {
        try {
            $on = $this->selfCheck->switches();
        } catch (\Throwable $e) {
            $on = array_fill_keys(SelfCheck::TRANSFORMS, false);
            $this->say('rustpack: switches unreadable, behaviour features off: ' . $e->getMessage(), true);
        }
        $items = [];
        foreach ($on as $name => $value) {
            $items[] = $name . '=' . ($value ? '1' : '0');
        }
        $this->say('rustpack: switches ' . implode(', ', $items));
        return implode(',', $items);
    }

    /**
     * The pub/static of the release before this one, for carry-forward.
     *
     * The bundle files of that release are kept next to the new ones, so a page stored there still
     * finds its bundles. Found only in the layout several deploy tools use: each release in its own folder below
     * `releases/`, next to a link `current` that points at the live one. While the static content is
     * built the link still points at the release before. Null in any other layout (said only to a
     * verbose output: it is the ordinary case), when there is no release before, or when `current`
     * already is this release (the binary would refuse it).
     *
     * @param string $root
     * @return string|null
     */
    private function previousStatic(string $root): ?string
    {
        if (basename(dirname($root)) !== 'releases') {
            $this->mention('rustpack: carry-forward: no releases folder next to a "current" link, nothing carried');
            return null;
        }
        $current = dirname($root, 2) . '/current/pub/static';
        $prev = realpath($current);
        if ($prev === false || !is_dir($prev)) {
            $this->say('rustpack: carry-forward: no previous release at ' . $current . ', nothing carried');
            return null;
        }
        if ($prev === realpath($root . '/pub/static')) {
            $this->say('rustpack: carry-forward: current is this release, nothing carried');
            return null;
        }
        $this->say('rustpack: carry-forward from ' . $prev);
        return $prev;
    }

    /**
     * Saves the integrity hashes of the bundle files of one theme's languages.
     *
     * @param string $area
     * @param string $theme
     * @param string[] $locales
     * @return int
     */
    private function saveIntegrity(string $area, string $theme, array $locales): int
    {
        $static = $this->filesystem->getDirectoryRead(DirectoryList::STATIC_VIEW);
        $count = 0;
        foreach ($locales as $locale) {
            $context = $area . '/' . $theme . '/' . $locale;
            $dir = $static->getAbsolutePath($context . '/rustpack');
            if (!is_file($dir . '/manifest.json') && is_file($dir . '/skip.json')) {
                // the binary built nothing for this theme (its pages do not load RequireJS)
                continue;
            }
            $manifest = is_file($dir . '/manifest.json')
                ? json_decode((string) file_get_contents($dir . '/manifest.json'), true)
                : null;
            if (!is_array($manifest)) {
                throw new \RuntimeException('no manifest for ' . $context);
            }
            $bunch = [];
            $entries = [$manifest['core'] ?? [], ...array_values((array) ($manifest['handles'] ?? []))];
            foreach ($entries as $e) {
                foreach ([(string) ($e['file'] ?? ''), (string) ($e['min_file'] ?? '')] as $f) {
                    if ($f === '' || str_contains($f, '/')) {
                        throw new \RuntimeException('bad file name in ' . $context);
                    }
                    $bunch[] = $this->integrityFactory->create(['data' => [
                        'hash' => $this->integrity($dir . '/' . $f),
                        'path' => $context . '/rustpack/' . $f,
                    ]]);
                }
            }
            if (!$this->integrityRepositoryPool->get($context)->saveBunch($bunch)) {
                throw new \RuntimeException('saveBunch failed for ' . $context);
            }
            $count += count($bunch);
        }
        return $count;
    }

    /**
     * The integrity hash of one bundle file.
     *
     * The two names of a bundle, and the same bundle in every language folder, are one file on disk
     * (hardlinks): it is read and hashed once per deploy.
     *
     * @param string $file
     * @return string
     */
    private function integrity(string $file): string
    {
        $stat = is_file($file) ? stat($file) : false;
        $key = is_array($stat) && $stat['ino'] > 0
            ? $stat['dev'] . ':' . $stat['ino'] . ':' . $stat['size'] . ':' . $stat['mtime'] . ':' . $stat['ctime']
            : null;
        if ($key !== null && isset($this->integrityOf[$key])) {
            return $this->integrityOf[$key];
        }
        $hash = $this->hashGenerator->generate((string) file_get_contents($file));
        if ($key !== null) {
            $this->integrityOf[$key] = $hash;
        }
        return $hash;
    }

    /**
     * Removes `rustpack/` of each given language of one theme.
     *
     * @param string $area
     * @param string $theme
     * @param string[] $locales
     * @return void
     */
    private function removeOutput(string $area, string $theme, array $locales): void
    {
        $write = $this->filesystem->getDirectoryWrite(DirectoryList::STATIC_VIEW);
        foreach ($locales as $locale) {
            $path = $area . '/' . $theme . '/' . $locale . '/rustpack';
            try {
                if ($write->isExist($path)) {
                    $write->delete($path);
                }
            } catch (\Throwable $e) {
                $this->logger->error('rustpack: could not remove ' . $path . ': ' . $e->getMessage());
            }
        }
    }

    /**
     * Whether `$value` is not in `$exclude` and is in `$include` (or `$include` is empty or holds 'all').
     *
     * @param string $value
     * @param string[] $include
     * @param string[] $exclude
     * @return bool
     */
    private function allowed(string $value, array $include, array $exclude): bool
    {
        if (in_array($value, $exclude, true)) {
            return false;
        }
        return in_array('all', $include, true) || $include === [] || in_array($value, $include, true);
    }

    /**
     * Logs the message (as an error when `$error`), and also writes it to the build's output.
     *
     * Without an output it goes to the console on the CLI.
     *
     * @param string $message
     * @param bool $error
     * @return void
     */
    private function say(string $message, bool $error = false): void
    {
        if ($error) {
            $this->failed = true;
            $this->logger->error($message);
        } else {
            $this->logger->info($message);
        }
        $this->console()?->writeln($message);
    }

    /**
     * A remark about an ordinary case: logged as debug, and written only to a verbose output.
     *
     * The console of the process is taken as not verbose.
     *
     * @param string $message
     * @return void
     */
    private function mention(string $message): void
    {
        $this->logger->debug($message);
        $this->output?->writeln($message, OutputInterface::VERBOSITY_VERBOSE);
    }

    /**
     * Where the build writes: its own output, else the console of the process on the CLI, else null.
     *
     * The console is made once per process.
     *
     * @return OutputInterface|null
     */
    private function console(): ?OutputInterface
    {
        if ($this->output !== null) {
            return $this->output;
        }
        if (PHP_SAPI !== 'cli') {
            return null;
        }
        return $this->console ??= new ConsoleOutput();
    }
}
