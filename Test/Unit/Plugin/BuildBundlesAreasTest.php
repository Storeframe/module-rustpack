<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Test\Unit\Plugin;

use Magento\Csp\Model\SubresourceIntegrity;
use Magento\Csp\Model\SubresourceIntegrity\HashGenerator;
use Magento\Csp\Model\SubresourceIntegrityFactory;
use Magento\Csp\Model\SubresourceIntegrityRepository;
use Magento\Csp\Model\SubresourceIntegrityRepositoryPool;
use Magento\Deploy\Service\DeployStaticContent;
use Magento\Framework\App\CacheInterface;
use Magento\Framework\App\Config\ScopeConfigInterface;
use Magento\Framework\App\Filesystem\DirectoryList;
use Magento\Framework\App\State;
use Magento\Framework\App\View\Deployment\Version\Storage\File as VersionFile;
use Magento\Framework\App\View\Deployment\Version\StorageInterface;
use Magento\Framework\Component\ComponentRegistrar;
use Magento\Framework\Filesystem;
use Magento\Framework\Filesystem\Directory\ReadFactory;
use Magento\Framework\Filesystem\Directory\WriteFactory;
use Magento\Framework\Filesystem\DriverPool;
use Magento\Framework\Lock\LockManagerInterface;
use Magento\Store\Api\Data\StoreInterface;
use Magento\Store\Model\StoreManagerInterface;
use PHPUnit\Framework\TestCase;
use Psr\Log\LoggerInterface;
use Storeframe\Rustpack\Console\Command\Build;
use Storeframe\Rustpack\Console\Command\Status;
use Storeframe\Rustpack\Model\Binary;
use Storeframe\Rustpack\Model\Build\BundleBuilder;
use Storeframe\Rustpack\Model\Build\SourcePublisher;
use Storeframe\Rustpack\Model\DevPageCache;
use Storeframe\Rustpack\Model\ErrorCounter;
use Storeframe\Rustpack\Model\InUse;
use Storeframe\Rustpack\Model\SelfCheck;
use Storeframe\Rustpack\Model\StepBack;
use Storeframe\Rustpack\Model\StorefrontPage;
use Storeframe\Rustpack\Plugin\BuildBundles;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\BufferedOutput;
use Symfony\Component\Console\Output\OutputInterface;

/**
 * The areas Model/Build/BundleBuilder.php builds at a static content deploy (started by
 * Plugin/BuildBundles.php) or by `rustpack:build`: the admin always, the storefront only with its
 * build switch, a theme without RequireJS without bundles, only what is in use (Model/InUse), and
 * what Model/SelfCheck.php and Console/Command/Status.php say about the result. The binary is a test
 * double of Model/Binary that writes what the real one writes; the files are real files in a
 * temporary folder, read and written through Magento's real Filesystem.
 */
class BuildBundlesAreasTest extends TestCase
{
    /** @var string[] temporary release folders made by this test */
    private array $roots = [];

    /** @var array<string, int> the build switch on, static signing on */
    private const ON = [SelfCheck::XML_STOREFRONT_BUILD => 1, 'dev/static/sign' => 1];

    protected function tearDown(): void
    {
        foreach ($this->roots as $root) {
            if (is_dir($root)) {
                self::remove($root);
            }
        }
        $this->roots = [];
        putenv('RUSTPACK_SWITCHES');
    }

    /**
     * Removes a folder and everything in it.
     *
     * @param string $dir
     * @return void
     */
    private static function remove(string $dir): void
    {
        foreach (glob($dir . '/*') ?: [] as $f) {
            is_dir($f) && !is_link($f) ? self::remove($f) : unlink($f);
        }
        rmdir($dir);
    }

    /**
     * Magento's real Filesystem over a release folder (pub/static below it).
     *
     * @param string $root
     * @return Filesystem
     */
    private static function filesystem(string $root): Filesystem
    {
        $drivers = new DriverPool();
        return new Filesystem(new DirectoryList($root), new ReadFactory($drivers), new WriteFactory($drivers));
    }

    /**
     * A test double of the binary: records each build and writes what the real one writes.
     *
     * @param string $root the release folder its builds write into
     * @return Binary
     */
    private function binary(string $root): Binary
    {
        return new class($root, $this->createStub(ComponentRegistrar::class)) extends Binary {
            /** @var string[] `<area> <theme> <locales>` */
            public array $builds = [];
            /** @var string[] themes whose pages do not load RequireJS */
            public array $noRequireJs = [];
            /** @var string[] themes whose build fails */
            public array $failing = [];
            /** @var int */
            public int $problemAsked = 0;
            /** @var array[] per build: every argument after the previous release (a deploy hands the switches) */
            public array $more = [];
            /** @var string[]|null with --dev-symlinks: the files dev-sources.json lists, below the context folder; null: none written */
            public ?array $sources = ['Vendor_Base/js/a.js'];

            /**
             * @param string $root
             * @param ComponentRegistrar $registrar
             */
            public function __construct(private readonly string $root, ComponentRegistrar $registrar)
            {
                parent::__construct($registrar, 'x86_64');
            }

            /**
             * @inheritdoc
             */
            public function problem(): ?string
            {
                $this->problemAsked++;
                return null;
            }

            /**
             * @inheritdoc
             */
            public function path(): string
            {
                return 'stand-in';
            }

            /**
             * @inheritdoc
             */
            public function version(): ?string
            {
                return self::ACCEPTED_VERSION;
            }

            /**
             * @inheritdoc
             */
            public function build(
                string $root,
                string $area,
                string $theme,
                array $locales,
                int $threads,
                ?string $previous = null,
                ...$more
            ): array {
                $this->more[] = $more;
                $this->builds[] = $area . ' ' . $theme . ' ' . implode(',', $locales);
                $versionFile = $this->root . '/pub/static/deployed_version.txt';
                $version = is_file($versionFile) ? trim((string) file_get_contents($versionFile)) : '7';
                foreach ($locales as $locale) {
                    $dir = $this->root . '/pub/static/' . $area . '/' . $theme . '/' . $locale . '/rustpack';
                    is_dir($dir) || mkdir($dir, 0777, true);
                    if (in_array($theme, $this->noRequireJs, true)) {
                        file_put_contents($dir . '/skip.json', json_encode(
                            ['format' => 1, 'deployed_version' => $version, 'reason' => 'no-requirejs']
                        ));
                        continue;
                    }
                    $js = 'define("a",[],function(){});';
                    foreach (['core.aaaa.js', 'core.aaaa.min.js'] as $f) {
                        file_put_contents($dir . '/' . $f, $js);
                    }
                    if (in_array($theme, $this->failing, true)) {
                        continue;
                    }
                    $rjs = dirname($dir) . '/requirejs/require.min.js';
                    if (($more[1] ?? false) === true && $this->sources !== null) {
                        // --dev-symlinks: every examined file, as the stat of its path in pub/static
                        clearstatcache();
                        $files = [];
                        foreach ($this->sources as $path) {
                            $stat = stat(dirname($dir) . '/' . $path);
                            $files[] = ['path' => $path, 'size' => $stat['size'], 'mtime' => $stat['mtime']];
                        }
                        file_put_contents(
                            $dir . '/' . SelfCheck::DEV_SOURCES_FILE,
                            json_encode(['format' => 1, 'files' => $files])
                        );
                    }
                    $core = [
                        'file' => 'core.aaaa.js',
                        'min_file' => 'core.aaaa.min.js',
                        'sha256' => hash('sha256', $js),
                        'modules' => ['a'],
                    ];
                    file_put_contents($dir . '/manifest.json', json_encode([
                        'format' => 1,
                        'deployed_version' => $version,
                        'requirejs' => ['file' => 'requirejs/require.min.js', 'sha256' => hash_file('sha256', $rjs)],
                        'core' => $core,
                        'handles' => [],
                        'features' => ['preload' => true],
                    ]));
                }
                if (in_array($theme, $this->failing, true)) {
                    return ['exit' => 4, 'stdout' => '', 'stderr' => 'build check: stand-in failure', 'seconds' => 0.1];
                }
                $out = in_array($theme, $this->noRequireJs, true)
                    ? "$area/$theme: no RequireJS on this theme, nothing built"
                    : "$area/$theme: built";
                return ['exit' => 0, 'stdout' => $out . "\n", 'stderr' => '', 'seconds' => 0.1];
            }
        };
    }

    /**
     * A deployed release in a temporary folder: one admin theme, a storefront theme, a storefront
     * theme without RequireJS, and a storefront theme with no RequireJS config file at all.
     *
     * @param array<string, mixed> $config config path (or `path|store id`) => value; 'throw' makes every read fail;
     *     'mode' the application mode (default production); 'version-file' reads the deploy version from
     *     pub/static/deployed_version.txt (else it is 7); 'releases' puts the release in `releases/2` of a
     *     folder of its own (returned as 'base')
     * @return array<string, mixed> root, binary, saved (context => saved hashes), log, builder, plugin, selfCheck,
     *     cache, inUse, publisher, stepBack
     */
    private function release(array $config = []): array
    {
        $base = sys_get_temp_dir() . '/rustpack-areas-test-' . bin2hex(random_bytes(4));
        $root = empty($config['releases']) ? $base : $base . '/releases/2';
        $this->roots[] = $base;
        $contexts = [
            'adminhtml/Acme/backend/en_US',
            'frontend/Acme/store/en_US',
            'frontend/Acme/store/nl_NL',
            'frontend/Acme/plain/en_US',
            'frontend/Acme/bare/en_US',
        ];
        // one module source file outside pub/static, as a developer-mode shop has it (older than any build)
        $source = $root . '/app/code/Vendor/Base/view/base/web/js/a.js';
        mkdir(dirname($source), 0777, true);
        file_put_contents($source, 'define("Vendor_Base/js/a",[],function(){});');
        touch($source, time() - 100);
        foreach ($contexts as $context) {
            $dir = $root . '/pub/static/' . $context;
            mkdir($dir . '/requirejs', 0777, true);
            mkdir($dir . '/Storeframe_Rustpack/js', 0777, true);
            file_put_contents($dir . '/requirejs/require.min.js', 'var requirejs;');
            file_put_contents($dir . '/Storeframe_Rustpack/js/fallback.min.js', '');
            if (!str_contains($context, '/bare/')) {
                file_put_contents($dir . '/requirejs-config.min.js', '');
            }
        }
        $value = static function ($path, $scopeType = 'default', $scopeCode = null) use ($config) {
            if (!empty($config['throw'])) {
                throw new \RuntimeException('no database');
            }
            return $config[$path . '|' . $scopeCode] ?? $config[$path] ?? null;
        };
        $scope = $this->createStub(ScopeConfigInterface::class);
        $scope->method('getValue')->willReturnCallback($value);
        $scope->method('isSetFlag')->willReturnCallback(
            static fn($path, $scopeType = 'default', $scopeCode = null): bool => !empty(
                $value($path, $scopeType, $scopeCode)
            )
        );
        $cacheData = [];
        $cacheTags = [];
        $cache = $this->createStub(CacheInterface::class);
        $cache->method('load')->willReturnCallback(
            static function ($id) use (&$cacheData) {
                return $cacheData[$id] ?? false;
            }
        );
        $cache->method('save')->willReturnCallback(
            static function ($data, $id, $tags = []) use (&$cacheData, &$cacheTags): bool {
                $cacheData[$id] = $data;
                $cacheTags[$id] = $tags;
                return true;
            }
        );
        // as Magento's cache: removes the entries that carry every given tag
        $cache->method('clean')->willReturnCallback(
            static function ($tags = []) use (&$cacheData, &$cacheTags): bool {
                foreach (array_keys($cacheData) as $id) {
                    if (!array_diff($tags, $cacheTags[$id] ?? [])) {
                        unset($cacheData[$id], $cacheTags[$id]);
                    }
                }
                return true;
            }
        );
        $state = $this->createStub(State::class);
        $state->method('getMode')->willReturn($config['mode'] ?? State::MODE_PRODUCTION);
        $filesystem = self::filesystem($root);
        $version = $this->createStub(StorageInterface::class);
        $version->method('load')->willReturn('7');
        if (!empty($config['version-file'])) {
            $version = new VersionFile($filesystem, DirectoryList::STATIC_VIEW, 'deployed_version.txt');
        }
        $selfCheck = new SelfCheck($scope, $state, $filesystem, $version, $cache);
        $binary = $this->binary($root);
        $binary->noRequireJs = ['Acme/plain'];

        $saved = [];
        $pool = $this->createStub(SubresourceIntegrityRepositoryPool::class);
        $pool->method('get')->willReturnCallback(
            function (string $context) use (&$saved): SubresourceIntegrityRepository {
                $repository = $this->createStub(SubresourceIntegrityRepository::class);
                $repository->method('saveBunch')->willReturnCallback(
                    static function (array $bunch) use (&$saved, $context): bool {
                        $saved[$context] = count($bunch);
                        return true;
                    }
                );
                return $repository;
            }
        );
        $factory = $this->createStub(SubresourceIntegrityFactory::class);
        $factory->method('create')->willReturnCallback(
            static fn(array $args = []): SubresourceIntegrity => new SubresourceIntegrity($args['data'] ?? [])
        );

        $log = [];
        $logger = $this->createStub(LoggerInterface::class);
        $logger->method('error')->willReturnCallback(
            static function ($message) use (&$log): void {
                $log[] = 'error: ' . preg_replace('/\d+\.\ds/', 'Ns', (string) $message);
            }
        );
        $logger->method('info')->willReturnCallback(
            static function ($message) use (&$log): void {
                $log[] = preg_replace('/\d+\.\ds/', 'Ns', (string) $message);
            }
        );
        // what is in use: every deployed theme and language, unless a case sets an answer for an area
        $inUse = new class extends InUse {
            /** @var array<string, array|null> area => answer */
            public array $answers = [];
            /** @var string[] the areas asked for */
            public array $asked = [];

            /**
             * No configuration, store manager or database: the answers are set by the test.
             */
            public function __construct()
            {
                $this->answers = [];
            }

            /**
             * @inheritdoc
             */
            public function of(string $area): ?array
            {
                $this->asked[] = $area;
                return array_key_exists($area, $this->answers) ? $this->answers[$area] : [
                    'themes' => [
                        'Acme/backend' => true,
                        'Acme/store' => true,
                        'Acme/plain' => true,
                        'Acme/bare' => true,
                    ],
                    'locales' => ['en_US' => true, 'nl_NL' => true],
                ];
            }

            /**
             * @inheritdoc
             */
            public function why(): string
            {
                return 'stand-in reason';
            }
        };
        // outside production: links the source file into every deployed context of the area, as Magento's
        // developer mode does
        $publisher = new class($root, $source) extends SourcePublisher {
            /** @var string[] the areas filled */
            public array $areas = [];

            /**
             * @param string $root
             * @param string $source
             */
            public function __construct(private readonly string $root, private readonly string $source)
            {
            }

            /**
             * @inheritdoc
             */
            public function publish(string $area): array
            {
                $this->areas[] = $area;
                $done = [];
                foreach (glob($this->root . '/pub/static/' . $area . '/*/*/*', GLOB_ONLYDIR) ?: [] as $dir) {
                    $link = $dir . '/Vendor_Base/js/a.js';
                    is_dir(dirname($link)) || mkdir(dirname($link), 0777, true);
                    is_link($link) || symlink($this->source, $link);
                    $done[substr($dir, strlen($this->root . '/pub/static/'))] = ['files' => 1, 'failed' => 0];
                }
                return $done;
            }
        };
        $stepBack = new StepBack($cache, $selfCheck, $this->lock());
        $builder = new BundleBuilder(
            $binary,
            $filesystem,
            new HashGenerator(),
            $factory,
            $pool,
            $logger,
            $selfCheck,
            $inUse,
            $publisher,
            $stepBack
        );
        return [
            'root' => $root,
            'base' => $base,
            'scope' => $scope,
            'state' => $state,
            'version' => $version,
            'binary' => $binary,
            'saved' => &$saved,
            'log' => &$log,
            'builder' => $builder,
            'plugin' => new BuildBundles($builder),
            'selfCheck' => $selfCheck,
            'cache' => $cache,
            'inUse' => $inUse,
            'publisher' => $publisher,
            'stepBack' => $stepBack,
        ];
    }

    /**
     * The plugin after a static content deploy with these options.
     *
     * @param array<string, mixed> $r a release
     * @param array<string, mixed> $options
     * @return mixed
     */
    private function deploy(array $r, array $options = [])
    {
        return $r['plugin']->afterDeploy($this->createStub(DeployStaticContent::class), 'result', $options);
    }

    /**
     * The log lines of a release that pass a filter.
     *
     * @param array<string, mixed> $r a release
     * @param callable $keep
     * @return string[]
     */
    private static function logged(array $r, callable $keep): array
    {
        return array_values(array_filter((array) $r['log'], $keep));
    }

    /**
     * The error lines of a release.
     *
     * @param array<string, mixed> $r a release
     * @return string[]
     */
    private static function errors(array $r): array
    {
        return self::logged($r, static fn(string $l): bool => str_starts_with($l, 'error'));
    }

    /**
     * A lock manager that always grants the lock.
     *
     * @return LockManagerInterface
     */
    private function lock(): LockManagerInterface
    {
        $lock = $this->createStub(LockManagerInterface::class);
        $lock->method('lock')->willReturn(true);
        $lock->method('unlock')->willReturn(true);
        return $lock;
    }

    /**
     * Two store views: nl (id 1) and de (id 2).
     *
     * @return StoreManagerInterface
     */
    private function stores(): StoreManagerInterface
    {
        $views = [];
        foreach ([1 => 'nl', 2 => 'de'] as $id => $code) {
            $store = $this->createStub(StoreInterface::class);
            $store->method('getId')->willReturn($id);
            $store->method('getCode')->willReturn($code);
            $views[] = $store;
        }
        $stores = $this->createStub(StoreManagerInterface::class);
        $stores->method('getStores')->willReturn($views);
        return $stores;
    }

    /**
     * Console/Command/Status over a release.
     *
     * @param array<string, mixed> $r a release
     * @param StepBack $stepBack
     * @return Status
     */
    private function statusCommand(array $r, StepBack $stepBack): Status
    {
        $errors = $this->createStub(ErrorCounter::class);
        $errors->method('day')->willReturn(['events' => [], 'ids' => []]);
        return new Status(
            $r['selfCheck'],
            $this->binary(''),
            self::filesystem($r['root']),
            $errors,
            $stepBack,
            $this->stores(),
            $this->createStub(DevPageCache::class)
        );
    }

    /**
     * The storefront part of rustpack:status, the time of a step-back replaced by `T`.
     *
     * @param array<string, mixed> $r a release
     * @param StepBack $stepBack
     * @return string[]
     */
    private function storefrontLines(array $r, StepBack $stepBack): array
    {
        $method = (new \ReflectionClass(Status::class))->getMethod('storefrontLines');
        return preg_replace(
            '/first \d{4}-\d\d-\d\d \d\d:\d\d UTC/',
            'first T UTC',
            $method->invoke($this->statusCommand($r, $stepBack))
        );
    }

    /**
     * A release with the build switch on, deployed in full.
     *
     * @return array<string, mixed>
     */
    private function deployedOn(): array
    {
        $r = $this->release(self::ON);
        $this->deploy($r);
        return $r;
    }

    public function testBuildSwitchOff(): void
    {
        // the build switch is off: the admin as before, nothing for the storefront
        $r = $this->release();
        self::assertSame('result', $this->deploy($r), 'off: the deploy result is handed back');
        self::assertSame(['adminhtml Acme/backend en_US'], $r['binary']->builds, 'off: only the admin theme is built');
        self::assertTrue(in_array(
            'rustpack: storefront bundles not built (rustpack/storefront/build is off)',
            (array) $r['log'],
            true
        ), 'off: said so');
        self::assertSame(
            [
                'rustpack: adminhtml/Acme/backend: built',
                'rustpack: adminhtml/Acme/backend 1 locale(s) in Ns, 2 SRI hashes saved',
                'rustpack: all admin themes done in Ns',
            ],
            self::logged($r, static fn(string $l): bool => str_contains($l, 'admin')),
            'off: the admin lines are the ones of before'
        );
        self::assertSame(
            [],
            glob($r['root'] . '/pub/static/frontend/*/*/*/rustpack'),
            'off: no storefront folder got a rustpack folder'
        );
        // the switches travel as an argument of the build (the binary gets them as its own environment)
        self::assertSame(
            [['template_guard=0,grid_data_once=0,grid_rows_early=0,pagebuilder_on_open=0']],
            $r['binary']->more,
            'off: the binary is handed the switches and nothing else after the previous release'
        );
        self::assertSame(
            ['adminhtml/Acme/backend/en_US' => 2],
            (array) $r['saved'],
            'off: integrity saved for the admin only'
        );

        // off, and a deploy of the storefront area only: the binary is not even asked
        $r = $this->release();
        $this->deploy($r, ['area' => ['frontend']]);
        self::assertSame(
            [[], 0],
            [$r['binary']->builds, $r['binary']->problemAsked],
            'off, storefront-only deploy: nothing built, binary not checked'
        );
    }

    public function testBuildSwitchOn(): void
    {
        // the build switch is on: the admin first, then every storefront theme that has a RequireJS config
        $r = $this->deployedOn();
        self::assertSame(
            ['adminhtml Acme/backend en_US', 'frontend Acme/plain en_US', 'frontend Acme/store en_US,nl_NL'],
            $r['binary']->builds,
            'on: admin, then the storefront themes with their locales'
        );
        self::assertFalse(
            in_array('frontend Acme/bare en_US', $r['binary']->builds, true),
            'on: a theme with no RequireJS config file is not handed to the binary'
        );
        self::assertSame(
            ['adminhtml/Acme/backend/en_US' => 2, 'frontend/Acme/store/en_US' => 2, 'frontend/Acme/store/nl_NL' => 2],
            (array) $r['saved'],
            'on: integrity saved for the built contexts, none for the theme without RequireJS'
        );
        self::assertSame(
            [
                'rustpack: frontend/Acme/plain: no RequireJS on this theme, nothing built',
                'rustpack: frontend/Acme/plain 1 locale(s) in Ns, 0 SRI hashes saved',
                'rustpack: frontend/Acme/plain 0 of 1 locale(s) verified for storefront pages',
            ],
            self::logged($r, static fn(string $l): bool => str_contains($l, 'Acme/plain')),
            'on: the theme without RequireJS is reported, not failed'
        );
        self::assertTrue(
            is_file($r['root'] . '/pub/static/frontend/Acme/plain/en_US/rustpack/skip.json'),
            'on: its marker stays'
        );
        self::assertSame(
            [true, true],
            [
                in_array(
                    'rustpack: frontend/Acme/store 2 locale(s) in Ns, 4 SRI hashes saved',
                    (array) $r['log'],
                    true
                ),
                in_array('rustpack: all storefront themes done in Ns', (array) $r['log'], true),
            ],
            'on: time per theme and per area'
        );
        $static = $r['root'] . '/pub/static/';
        self::assertSame(
            [true, true, true, false],
            [
                in_array(
                    'rustpack: frontend/Acme/store 2 of 2 locale(s) verified for storefront pages',
                    (array) $r['log'],
                    true
                ),
                is_file($static . 'frontend/Acme/store/en_US/rustpack/verified.json'),
                is_file($static . 'frontend/Acme/store/nl_NL/rustpack/verified.json'),
                is_file($static . 'adminhtml/Acme/backend/en_US/rustpack/verified.json'),
            ],
            'on: every built storefront locale is verified at deploy, the admin is not stamped'
        );
        self::assertSame([], self::errors($r), 'on: no error line');
    }

    public function testSelfCheckAfterTheDeploy(): void
    {
        // what the self-check says about each context after that deploy
        $r = $this->deployedOn();
        $sc = $r['selfCheck'];
        $skip = $r['root'] . '/pub/static/frontend/Acme/plain/en_US/rustpack/skip.json';
        $c = $sc->context('frontend/Acme/store/en_US');
        self::assertSame(
            [true, 'requirejs/require.min.js', true],
            [$c['ok'], $c['requirejs'] ?? null, $c['fallback'] ?? null],
            'self-check: storefront context ready, with the file names the storefront injection needs'
        );
        self::assertSame(
            ['ok' => false, 'reason' => 'no RequireJS on this theme'],
            $sc->context('frontend/Acme/plain/en_US'),
            'self-check: theme without RequireJS'
        );
        self::assertSame(
            'no manifest for frontend/Acme/bare/en_US',
            $sc->context('frontend/Acme/bare/en_US')['reason'],
            'self-check: theme that was never built'
        );
        file_put_contents($skip, json_encode(['format' => 1, 'deployed_version' => '6', 'reason' => 'no-requirejs']));
        self::assertSame(
            'no manifest for frontend/Acme/plain/en_US',
            $sc->context('frontend/Acme/plain/en_US', false)['reason'],
            'self-check: a marker of another deploy says nothing'
        );
        file_put_contents($skip, json_encode(['format' => 1, 'deployed_version' => '7', 'reason' => '<b>text</b>']));
        self::assertSame(
            'no manifest for frontend/Acme/plain/en_US',
            $sc->context('frontend/Acme/plain/en_US', false)['reason'],
            'self-check: only the fixed marker word counts'
        );
        file_put_contents($skip, json_encode(['format' => 1, 'deployed_version' => '7', 'reason' => 'no-requirejs']));
        unlink($r['root'] . '/pub/static/frontend/Acme/store/nl_NL/Storeframe_Rustpack/js/fallback.min.js');
        $c = $sc->context('frontend/Acme/store/nl_NL', false);
        self::assertSame(
            [true, false],
            [$c['ok'], $c['fallback']],
            'self-check: fallback.js not deployed is told apart'
        );
    }

    public function testStorefrontRequestReadsTheDeployStamp(): void
    {
        // what a storefront request reads: the deploy's stamp, no bundle hashing
        $r = $this->deployedOn();
        $sc = $r['selfCheck'];
        $v = $sc->verifiedContext('frontend/Acme/store/en_US');
        self::assertSame([true, ['a']], [$v['ok'], $v['core']['modules']], 'verified context: usable');
        $bundle = $r['root'] . '/pub/static/frontend/Acme/store/en_US/rustpack/core.aaaa.js';
        file_put_contents($bundle, 'changed after the deploy');
        self::assertTrue(
            $sc->verifiedContext('frontend/Acme/store/en_US')['ok'],
            'verified context: a bundle is not hashed again in a request'
        );
        self::assertSame(
            'core.aaaa.js missing or sha256 differs',
            $sc->context('frontend/Acme/store/en_US', false)['reason'],
            'the full check (deploy, status) still sees the changed bundle'
        );
        file_put_contents($bundle, 'define("a",[],function(){});');
        unlink($bundle);
        self::assertSame(
            'core.aaaa.js missing or sha256 differs',
            $sc->verifiedContext('frontend/Acme/store/en_US')['reason'],
            'verified context: a missing bundle is seen'
        );
        file_put_contents($bundle, 'define("a",[],function(){});');
        $manifest = $r['root'] . '/pub/static/frontend/Acme/store/en_US/rustpack/manifest.json';
        $kept = (string) file_get_contents($manifest);
        file_put_contents($manifest, str_replace('"modules":["a"]', '"modules":["a","b"]', $kept));
        self::assertSame(
            ['ok' => false, 'reason' => 'not verified at deploy'],
            $sc->verifiedContext('frontend/Acme/store/en_US'),
            'verified context: a manifest changed after the deploy is refused'
        );
        file_put_contents($manifest, $kept);
        self::assertSame(
            'not verified at deploy',
            $sc->verifiedContext('adminhtml/Acme/backend/en_US')['reason'],
            'verified context: the admin, never stamped, is refused'
        );
        self::assertSame(
            'no RequireJS on this theme',
            $sc->verifiedContext('frontend/Acme/plain/en_US')['reason'],
            'verified context: a theme without RequireJS keeps its own reason'
        );
        self::assertFalse(
            $sc->stamp('frontend/Acme/bare/en_US'),
            'stamp: refused for a context that fails the full check'
        );
    }

    public function testStatusStorefrontPart(): void
    {
        // rustpack:status, the storefront part, after the deploy; nl_NL has no fallback.js deployed
        $r = $this->deployedOn();
        unlink($r['root'] . '/pub/static/frontend/Acme/store/nl_NL/Storeframe_Rustpack/js/fallback.min.js');
        $stepBack = new StepBack($r['cache'], $r['selfCheck'], $this->lock());
        $stepBack->record('frontend/Acme/store/en_US', 'nl', 'page_one', 'marker-stripped');
        self::assertSame(
            [
                'storefront build switch (rustpack/storefront/build, acts at a static content deploy): on',
                '  store view nl (rustpack/storefront/enabled): off',
                '  store view de (rustpack/storefront/enabled): off',
                '  frontend/Acme/bare/en_US: not ready: no manifest for frontend/Acme/bare/en_US',
                '  frontend/Acme/plain/en_US: no RequireJS on this theme, no bundles',
                '  frontend/Acme/store/en_US: ready (core 1 modules, 0 handle bundles)',
                '  frontend/Acme/store/nl_NL: ready (core 1 modules, 0 handle bundles); fallback.js not deployed,'
                    . ' pages load the normal way',
                'storefront: READY, switched OFF (2 of 4 storefront theme/locale contexts ready, 1 without RequireJS)',
                'storefront step-backs since this deploy: 1',
                '  store view nl, frontend/Acme/store/en_US, page type page_one: marker-stripped'
                    . ' (1 times, first T UTC)',
            ],
            $this->storefrontLines($r, $stepBack),
            'status: storefront part'
        );
    }

    public function testStatusPerStoreViewNotBuilt(): void
    {
        // on for one store view with an exclusion list; nothing built yet
        $r = $this->release([
            'dev/static/sign' => 1,
            'dev/js/merge_files|1' => 1,
            SelfCheck::XML_STOREFRONT_ENABLED . '|2' => 1,
            SelfCheck::XML_STOREFRONT_EXCLUDE . '|2' => 'page_two',
        ]);
        $out = $this->storefrontLines($r, new StepBack($r['cache'], $r['selfCheck'], $this->lock()));
        self::assertSame(
            [
                'storefront build switch (rustpack/storefront/build, acts at a static content deploy): off',
                '  store view nl (rustpack/storefront/enabled): off; no bundles on this store view:'
                    . ' dev/js/merge_files is on',
                '  store view de (rustpack/storefront/enabled): on; page types without bundles: page_two',
                'storefront: NOT BUILT (0 of 4 storefront theme/locale contexts ready, 0 without RequireJS)',
                'storefront step-backs since this deploy: 0',
            ],
            array_values(array_filter($out, static fn(string $l): bool => !str_contains($l, 'not ready'))),
            'status: per store view, and not built'
        );
    }

    public function testDeployOptions(): void
    {
        // on, the storefront area excluded from this deploy
        $r = $this->release(self::ON);
        $this->deploy($r, ['exclude-area' => ['frontend']]);
        self::assertSame(['adminhtml Acme/backend en_US'], $r['binary']->builds, 'on, storefront excluded: admin only');

        // on, a deploy of one storefront theme and one language
        $r = $this->release(self::ON);
        $this->deploy($r, ['area' => ['frontend'], 'theme' => ['Acme/store'], 'languages' => ['nl_NL']]);
        self::assertSame(['frontend Acme/store nl_NL'], $r['binary']->builds, 'on, one theme and language');

        // deploys that build nothing at all, as before
        $nothing = ['no-javascript' => true, 'dry-run' => true, 'refresh-content-version-only' => true];
        foreach ($nothing as $option => $on) {
            $r = $this->release(self::ON);
            $this->deploy($r, [$option => $on]);
            self::assertSame([], $r['binary']->builds, "$option: nothing built");
        }
    }

    public function testFailingTheme(): void
    {
        // on, one storefront theme fails its build: its output is removed, the rest is built, the deploy goes on
        $r = $this->release(self::ON);
        $r['binary']->failing = ['Acme/store'];
        self::assertSame('result', $this->deploy($r), 'failing theme: the deploy result is handed back');
        self::assertSame(3, count($r['binary']->builds), 'failing theme: every theme was tried');
        self::assertSame(
            [],
            glob($r['root'] . '/pub/static/frontend/Acme/store/*/rustpack'),
            'failing theme: its output is gone'
        );
        self::assertTrue(
            is_file($r['root'] . '/pub/static/adminhtml/Acme/backend/en_US/rustpack/manifest.json'),
            'failing theme: the admin is built'
        );
        self::assertSame(
            [
                'error: rustpack: frontend/Acme/store build failed (exit 4, Ns), no bundles:'
                    . ' build check: stand-in failure',
            ],
            self::errors($r),
            'failing theme: one error line'
        );
    }

    public function testUnreadableConfiguration(): void
    {
        // the configuration cannot be read at deploy: the storefront is not built, the admin is (features off,
        // as before)
        $r = $this->release(['throw' => true]);
        $this->deploy($r);
        self::assertSame(['adminhtml Acme/backend en_US'], $r['binary']->builds, 'unreadable config: admin only');
        self::assertTrue(in_array(
            'error: rustpack: storefront build switch unreadable, storefront not built: no database',
            (array) $r['log'],
            true
        ), 'unreadable config: said so');
    }

    public function testOnlyWhatIsInUseIsBuilt(): void
    {
        // only what is in use is built: one storefront theme in one language, the admin theme
        $r = $this->release(self::ON + [SelfCheck::XML_ADMIN_ENABLED => 1]);
        $r['inUse']->answers = [
            'adminhtml' => ['themes' => null, 'locales' => ['en_US' => true]],
            'frontend' => ['themes' => ['Acme/store' => true], 'locales' => ['nl_NL' => true, 'fr_FR' => true]],
        ];
        $static = $r['root'] . '/pub/static/';
        // a folder left by an earlier deploy into the same pub/static
        $stale = $static . 'frontend/Acme/plain/en_US/rustpack';
        mkdir($stale);
        file_put_contents($stale . '/core.old.js', 'old');
        self::assertSame('result', $this->deploy($r), 'in use: the deploy result is handed back');
        self::assertSame(
            ['adminhtml Acme/backend en_US', 'frontend Acme/store nl_NL'],
            $r['binary']->builds,
            'in use: only the theme and language in use are handed to the binary'
        );
        self::assertSame(['adminhtml', 'frontend'], $r['inUse']->asked, 'in use: asked once per area');
        self::assertSame(
            [
                'rustpack: frontend: not in use, not built (2 of 2 marked): Acme/plain/en_US, Acme/store/en_US.'
                    . ' Read from the database this deploy is connected to; set rustpack/build/unused to 1 to'
                    . ' build everything.',
            ],
            self::logged($r, static fn(string $l): bool => str_contains($l, 'not in use')),
            'in use: said plainly, with the way back'
        );
        self::assertSame(
            [],
            self::logged($r, static fn(string $l): bool => str_contains($l, 'adminhtml:')),
            'in use: nothing is said about the admin, where everything deployed is in use'
        );
        self::assertFalse(
            is_dir($static . 'frontend/Acme/bare/en_US/rustpack'),
            'in use: a theme with no RequireJS config file is left alone, as before'
        );
        self::assertSame(
            [['skip.json'], ['format' => 1, 'deployed_version' => '7', 'reason' => 'not-in-use']],
            [
                array_map('basename', glob($stale . '/*') ?: []),
                json_decode((string) file_get_contents($stale . '/skip.json'), true),
            ],
            'in use: the marker replaces what an earlier deploy left'
        );
        self::assertSame(
            ['adminhtml/Acme/backend/en_US' => 2, 'frontend/Acme/store/nl_NL' => 2],
            (array) $r['saved'],
            'in use: integrity saved for the built contexts only'
        );
        self::assertSame(
            [false, true],
            [
                is_file($static . 'frontend/Acme/store/en_US/rustpack/verified.json'),
                is_file($static . 'frontend/Acme/store/nl_NL/rustpack/verified.json'),
            ],
            'in use: only the built storefront context is stamped'
        );
        self::assertSame([], self::errors($r), 'in use: no error line');
        $sc = $r['selfCheck'];
        self::assertSame(
            ['ok' => false, 'reason' => 'not in use, not built'],
            $sc->context('frontend/Acme/store/en_US', false),
            'in use: the self-check of a skipped context fails with a fixed reason'
        );
        self::assertSame(
            ['ok' => false, 'reason' => 'not in use, not built'],
            $sc->verifiedContext('frontend/Acme/store/en_US'),
            'in use: so does the check a storefront request makes'
        );
        self::assertTrue($sc->verifiedContext('frontend/Acme/store/nl_NL')['ok'], 'in use: the built context is ready');
        file_put_contents(
            $stale . '/skip.json',
            json_encode(['format' => 1, 'deployed_version' => '6', 'reason' => 'not-in-use'])
        );
        self::assertSame(
            'no manifest for frontend/Acme/plain/en_US',
            $sc->context('frontend/Acme/plain/en_US', false)['reason'],
            'in use: a marker of another deploy says nothing'
        );
        file_put_contents(
            $stale . '/skip.json',
            json_encode(['format' => 1, 'deployed_version' => '7', 'reason' => 'not-in-use'])
        );
        $lines = $this->storefrontLines($r, new StepBack($r['cache'], $sc, $this->lock()));
        self::assertSame(
            [
                '  frontend/Acme/bare/en_US: not ready: no manifest for frontend/Acme/bare/en_US',
                '  frontend/Acme/plain/en_US: not in use, not built',
                '  frontend/Acme/store/en_US: not in use, not built',
                '  frontend/Acme/store/nl_NL: ready (core 1 modules, 0 handle bundles)',
                'storefront: READY, switched OFF (1 of 4 storefront theme/locale contexts ready, 0 without RequireJS,'
                    . ' 2 not in use)',
            ],
            array_values(array_filter(
                $lines,
                static fn(string $l): bool => str_contains($l, 'frontend/') || str_starts_with($l, 'storefront:')
            )),
            'in use: rustpack:status, storefront part'
        );
    }

    public function testAdminLanguageNotInUse(): void
    {
        // an admin language that is not in use: marked, and rustpack:status says so in its admin part
        $r = $this->release(self::ON + [SelfCheck::XML_ADMIN_ENABLED => 1]);
        $extra = $r['root'] . '/pub/static/adminhtml/Acme/backend/nl_NL';
        mkdir($extra . '/requirejs', 0777, true);
        file_put_contents($extra . '/requirejs/require.min.js', 'var requirejs;');
        file_put_contents($extra . '/requirejs-config.min.js', '');
        $r['inUse']->answers = ['adminhtml' => ['themes' => null, 'locales' => ['en_US' => true]]];
        $this->deploy($r, ['area' => ['adminhtml']]);
        self::assertSame(
            ['adminhtml Acme/backend en_US'],
            $r['binary']->builds,
            'admin language not in use: not built'
        );
        $said = [];
        $output = $this->createStub(OutputInterface::class);
        $output->method('writeln')->willReturnCallback(
            static function ($messages) use (&$said): void {
                foreach ((array) $messages as $message) {
                    $said[] = $message;
                }
            }
        );
        $status = $this->statusCommand($r, new StepBack($r['cache'], $r['selfCheck'], $this->lock()));
        $execute = (new \ReflectionClass(Status::class))->getMethod('execute');
        $execute->invoke($status, $this->createStub(InputInterface::class), $output);
        self::assertSame(
            [
                '  adminhtml/Acme/backend/en_US: ready (core 1 modules, 0 handle bundles)',
                '  adminhtml/Acme/backend/nl_NL: not in use, not built',
                'result: READY, switched ON (1 of 2 admin theme/locale contexts ready, 1 not in use)',
            ],
            array_values(array_filter(
                $said,
                static fn(string $l): bool => str_contains($l, 'adminhtml/') || str_starts_with($l, 'result:')
            )),
            'admin language not in use: rustpack:status, admin part'
        );
    }

    public function testNamedThemesAndLanguagesAreBuilt(): void
    {
        // a theme or a language named on the deploy command is built, in use or not
        $narrow = ['frontend' => ['themes' => ['Acme/store' => true], 'locales' => ['nl_NL' => true]]];
        $r = $this->release(self::ON);
        $r['inUse']->answers = $narrow;
        $this->deploy($r, ['area' => ['frontend'], 'theme' => ['Acme/plain']]);
        self::assertSame(
            ['frontend Acme/plain en_US'],
            $r['binary']->builds,
            'named theme, not in use, deployed in no language in use: built all the same'
        );

        $r = $this->release(self::ON);
        $r['inUse']->answers = $narrow;
        $this->deploy($r, ['area' => ['frontend'], 'theme' => ['Acme/plain'], 'languages' => ['en_US']]);
        self::assertSame(
            ['frontend Acme/plain en_US'],
            $r['binary']->builds,
            'named theme and language, neither in use: built'
        );
        self::assertSame(
            [],
            self::logged($r, static fn(string $l): bool => str_contains($l, 'not in use')),
            'named theme and language: nothing is marked as not in use'
        );

        $r = $this->release(self::ON);
        $r['inUse']->answers = $narrow;
        $this->deploy($r, ['area' => ['frontend'], 'languages' => ['en_US', 'nl_NL']]);
        self::assertSame(
            ['frontend Acme/store en_US,nl_NL'],
            $r['binary']->builds,
            'named languages: built for the theme in use only'
        );

        $r = $this->release(self::ON);
        $r['inUse']->answers = $narrow;
        $this->deploy($r, ['area' => ['frontend'], 'theme' => ['all'], 'languages' => ['all']]);
        self::assertSame(
            ['frontend Acme/store nl_NL'],
            $r['binary']->builds,
            '"all" names nothing: only what is in use'
        );
    }

    public function testInUseNotKnownBuildsEverything(): void
    {
        // what is in use is not known: everything deployed is built, as before, and the reason is said
        $r = $this->release(self::ON);
        $r['inUse']->answers = ['adminhtml' => null, 'frontend' => null];
        $this->deploy($r);
        self::assertSame(
            ['adminhtml Acme/backend en_US', 'frontend Acme/plain en_US', 'frontend Acme/store en_US,nl_NL'],
            $r['binary']->builds,
            'not known: everything is built'
        );
        self::assertSame(
            [
                'rustpack: adminhtml: every deployed theme and language is built (stand-in reason)',
                'rustpack: frontend: every deployed theme and language is built (stand-in reason)',
            ],
            self::logged($r, static fn(string $l): bool => str_contains($l, 'every deployed')),
            'not known: said with the reason'
        );
        self::assertSame(
            1,
            count(glob($r['root'] . '/pub/static/*/*/*/*/rustpack/skip.json') ?: []),
            'not known: no marker anywhere'
        );

        // the answer names nothing that is deployed (a theme or a language): it cannot be right, everything is built
        $answers = [
            ['themes' => ['Other/theme' => true], 'locales' => ['en_US' => true]],
            ['themes' => ['Acme/store' => true], 'locales' => ['fr_FR' => true]],
        ];
        foreach ($answers as $answer) {
            $r = $this->release(self::ON);
            $r['inUse']->answers = ['frontend' => $answer];
            $this->deploy($r, ['area' => ['frontend']]);
            self::assertSame(
                ['frontend Acme/plain en_US', 'frontend Acme/store en_US,nl_NL'],
                $r['binary']->builds,
                'nothing deployed is in use: everything is built'
            );
            self::assertTrue(in_array(
                'rustpack: frontend: every deployed theme and language is built (none of them is among those in use)',
                (array) $r['log'],
                true
            ), 'nothing deployed is in use: said');
        }
    }

    public function testOwnCommandBuildsWhatIsMissing(): void
    {
        // started by its own command, after a static content deploy that did not start it: builds what is missing
        $r = $this->release(self::ON);
        $r['builder']->build([], true);
        self::assertSame(
            ['adminhtml Acme/backend en_US', 'frontend Acme/plain en_US', 'frontend Acme/store en_US,nl_NL'],
            $r['binary']->builds,
            'own command, nothing built yet: everything in use is built'
        );

        // started by its own command after the deploy already built: nothing is built twice, and it says so
        $r = $this->deployedOn();
        $r['binary']->builds = [];
        $r['builder']->build([], true);
        self::assertSame([], $r['binary']->builds, 'own command, already built: nothing built');
        self::assertSame(
            [
                'rustpack: adminhtml: already built for this deploy, nothing to do',
                'rustpack: frontend: already built for this deploy, nothing to do',
            ],
            self::logged($r, static fn(string $l): bool => str_contains($l, 'already built')),
            'own command, already built: said per area'
        );

        // a "not in use" marker of this deploy counts as an answer; one language whose bundles are gone is built
        // alone
        $r = $this->release(self::ON);
        $r['inUse']->answers = [
            'frontend' => ['themes' => ['Acme/store' => true], 'locales' => ['en_US' => true, 'nl_NL' => true]],
        ];
        $this->deploy($r);
        self::remove($r['root'] . '/pub/static/frontend/Acme/store/nl_NL/rustpack');
        $r['binary']->builds = [];
        $r['builder']->build([], true);
        self::assertSame(
            ['frontend Acme/store nl_NL'],
            $r['binary']->builds,
            'own command: only the missing language is built'
        );

        // bundles of an older deploy are no answer: built again
        $r = $this->release(self::ON);
        $this->deploy($r, ['area' => ['adminhtml']]);
        $m = $r['root'] . '/pub/static/adminhtml/Acme/backend/en_US/rustpack/manifest.json';
        $older = str_replace('"deployed_version":"7"', '"deployed_version":"6"', (string) file_get_contents($m));
        file_put_contents($m, $older);
        $r['binary']->builds = [];
        $r['builder']->build(['area' => ['adminhtml']], true);
        self::assertSame(
            ['adminhtml Acme/backend en_US'],
            $r['binary']->builds,
            'own command: bundles of another deploy are built again'
        );
    }

    public function testOwnCommandAfterADeployWithNamedThemes(): void
    {
        // the deploy named its themes: the themes it left out are not in use, so the command marks them and
        // builds nothing; a theme the deploy built because it was named keeps its bundles although it is not
        // in use
        $inUse = ['frontend' => ['themes' => ['Acme/store' => true], 'locales' => ['en_US' => true, 'nl_NL' => true]]];
        $r = $this->release(self::ON);
        $r['inUse']->answers = $inUse;
        $this->deploy($r, ['theme' => ['Acme/store', 'Acme/backend']]);
        $r['binary']->builds = [];
        $r['builder']->build([], true);
        $skip = $r['root'] . '/pub/static/frontend/Acme/plain/en_US/rustpack/skip.json';
        self::assertSame([], $r['binary']->builds, 'own command after a deploy with named themes: nothing built');
        self::assertTrue(is_file($skip), 'own command after a deploy with named themes: the left-out theme is marked');
        self::assertSame(
            [],
            self::logged($r, static fn(string $l): bool => str_contains($l, 'none of them')),
            'own command after a deploy with named themes: never "none of them is in use"'
        );

        $r = $this->release(self::ON);
        $r['inUse']->answers = $inUse;
        $this->deploy($r, ['theme' => ['Acme/plain', 'Acme/backend']]);
        $r['binary']->builds = [];
        $r['builder']->build([], true);
        $skip = $r['root'] . '/pub/static/frontend/Acme/plain/en_US/rustpack/skip.json';
        self::assertTrue(
            is_file($skip) && str_contains((string) file_get_contents($skip), 'no-requirejs'),
            'own command: a named theme the deploy built keeps its answer'
        );
        self::assertSame(
            ['frontend Acme/store en_US,nl_NL'],
            $r['binary']->builds,
            'own command: the theme in use that the deploy left out is built'
        );
    }

    public function testOwnCommandWithNoStorefrontStaticContent(): void
    {
        // an area with no deployed static content: nothing is said to be built
        $r = $this->release(self::ON);
        self::remove($r['root'] . '/pub/static/frontend');
        $r['builder']->build([], true);
        self::assertSame(
            [],
            self::logged($r, static fn(string $l): bool => str_contains($l, 'frontend: already built')),
            'own command, no storefront static content: not called already built'
        );
    }

    /**
     * Runs `rustpack:status` over a release: its exit code and its result line.
     *
     * @param array<string, mixed> $r a release
     * @return array{0: int, 1: string}
     */
    private function statusRun(array $r): array
    {
        $said = [];
        $output = $this->createStub(OutputInterface::class);
        $output->method('writeln')->willReturnCallback(
            static function ($messages) use (&$said): void {
                foreach ((array) $messages as $message) {
                    $said[] = $message;
                }
            }
        );
        $execute = new \ReflectionMethod(Status::class, 'execute');
        $code = $execute->invoke(
            $this->statusCommand($r, new StepBack($r['cache'], $r['selfCheck'], $this->lock())),
            $this->createStub(InputInterface::class),
            $output
        );
        $result = array_values(array_filter($said, static fn(string $l): bool => str_starts_with($l, 'result:')));
        return [$code, (string) strtok($result[0] ?? '', '(')];
    }

    public function testStatusExitCodes(): void
    {
        // 1 only when the admin result is NOT READY, also with JS bundling on; developer mode built by the
        // deploy in that mode is ready
        $cases = [
            'ready, switched on' => self::ON + [SelfCheck::XML_ADMIN_ENABLED => 1],
            'ready, switched off' => self::ON,
            'JS bundling on' => self::ON + [SelfCheck::XML_ADMIN_ENABLED => 1, 'dev/js/enable_js_bundling' => 1],
            'developer mode' => self::ON + [SelfCheck::XML_ADMIN_ENABLED => 1, 'mode' => State::MODE_DEVELOPER],
            'nothing built' => self::ON + [SelfCheck::XML_ADMIN_ENABLED => 1],
        ];
        $seen = [];
        foreach ($cases as $name => $config) {
            $r = $this->release($config);
            if ($name !== 'nothing built') {
                $this->deploy($r, ['area' => ['adminhtml']]);
            }
            $seen[$name] = $this->statusRun($r);
        }
        self::assertSame(
            [
                'ready, switched on' => [0, 'result: READY, switched ON '],
                'ready, switched off' => [0, 'result: READY, switched OFF '],
                'JS bundling on' => [1, 'result: NOT READY '],
                'developer mode' => [0, 'result: READY, switched ON '],
                'nothing built' => [1, 'result: NOT READY '],
            ],
            $seen,
            'new: rustpack:status exits 1 when NOT READY, 0 otherwise'
        );
    }

    /**
     * The exit code of `rustpack:build` over a release.
     *
     * @param array<string, mixed> $r a release
     * @param bool $strict with `--strict`
     * @return int
     */
    private function buildCommandExit(array $r, bool $strict): int
    {
        $input = $this->createStub(InputInterface::class);
        $input->method('getOption')->willReturnCallback(
            static fn(string $name) => $name === 'strict' ? $strict : '2'
        );
        return (new \ReflectionMethod(Build::class, 'execute'))
            ->invoke(new Build($r['builder']), $input, $this->createStub(OutputInterface::class));
    }

    public function testOwnCommandAlwaysSucceeds(): void
    {
        // rustpack:build never fails a deploy: a failing theme still gives success
        $codes = [];
        foreach (['builds' => [], 'a theme fails' => ['Acme/store']] as $name => $failing) {
            $r = $this->release(self::ON);
            $r['binary']->failing = $failing;
            $codes[$name] = $this->buildCommandExit($r, false);
        }
        self::assertSame(
            ['builds' => 0, 'a theme fails' => 0],
            $codes,
            'new: rustpack:build exits 0, also when a build fails'
        );
    }

    public function testOwnCommandStrict(): void
    {
        // --strict: the exit code tells a deploy that the build reported an error
        $codes = [];
        foreach (['builds' => [], 'a theme fails' => ['Acme/store']] as $name => $failing) {
            $r = $this->release(self::ON);
            $r['binary']->failing = $failing;
            $codes[$name] = $this->buildCommandExit($r, true);
        }
        $r = $this->deployedOn();
        $codes['nothing to do'] = $this->buildCommandExit($r, true);
        self::assertSame(
            ['builds' => 0, 'a theme fails' => 1, 'nothing to do' => 0],
            $codes,
            'rustpack:build --strict exits 1 only when a build failed'
        );
        self::assertTrue(
            (new Build($r['builder']))->getDefinition()->hasOption('strict'),
            'the command declares --strict'
        );
    }

    public function testABuildRemovesTheCachedCheckResults(): void
    {
        // a theme fails at the deploy, requests cache that failure; a later rustpack:build builds it
        $r = $this->release(self::ON);
        $r['binary']->failing = ['Acme/store'];
        $this->deploy($r);
        $context = 'frontend/Acme/store/en_US';
        $request = fn(): array => [
            'check' => !empty(
                (new SelfCheck($r['scope'], $r['state'], self::filesystem($r['root']), $r['version'], $r['cache']))
                    ->context($context)['ok']
            ),
            'page' => (new StorefrontPage(
                new SelfCheck($r['scope'], $r['state'], self::filesystem($r['root']), $r['version'], $r['cache']),
                $r['cache'],
                $this->lock()
            ))->get($context, ['default']) !== null,
        ];
        self::assertSame(['check' => false, 'page' => false], $request(), 'failed build: pages get nothing');
        $stepBack = $r['stepBack'];
        $stepBack->record($context, 'nl', 'core', 'marker-stripped');
        $r['binary']->failing = [];
        self::assertSame(0, $this->buildCommandExit($r, true), 'the second build succeeds');
        self::assertSame(
            ['check' => true, 'page' => true],
            $request(),
            'a request after the build sees the bundles, not the failure cached before it'
        );
        self::assertSame(
            'marker-stripped',
            $stepBack->reason($context, 'nl', 'core'),
            'production: a step-back stays until the next deploy'
        );
        // a build that has nothing to do leaves the cache alone
        $r['cache']->save('x', 'kept', [SelfCheck::CACHE_TAG]);
        $this->buildCommandExit($r, false);
        self::assertSame('x', $r['cache']->load('kept'), 'nothing built: nothing removed');
    }

    public function testCarryForwardFromTheReleaseBefore(): void
    {
        // no releases folder: the ordinary case, said only to a verbose output
        $said = [];
        $levels = ['normal' => OutputInterface::VERBOSITY_NORMAL, 'verbose' => OutputInterface::VERBOSITY_VERBOSE];
        foreach ($levels as $name => $level) {
            $r = $this->release(self::ON);
            $output = new BufferedOutput($level);
            $r['builder']->build([], true, $output);
            $said[$name] = [
                substr_count($output->fetch(), 'carry-forward'),
                count(self::logged($r, static fn(string $l): bool => str_contains($l, 'carry-forward'))),
            ];
        }
        self::assertSame(
            ['normal' => [0, 0], 'verbose' => [1, 0]],
            $said,
            'no releases folder: one line for a verbose output, none otherwise, none in the info log'
        );
        // `releases/2` next to a `current` link at `releases/1`: the static content of that release is handed on
        $r = $this->release(self::ON + ['releases' => true]);
        mkdir($r['base'] . '/releases/1/pub/static', 0777, true);
        self::assertSame(
            ['rustpack: carry-forward: no previous release at ' . $r['base'] . '/current/pub/static, nothing carried'],
            (function () use ($r): array {
                $this->deploy($r);
                return self::logged($r, static fn(string $l): bool => str_contains($l, 'carry-forward'));
            })(),
            'releases folder without a current link: said, nothing carried'
        );
        symlink($r['base'] . '/releases/1', $r['base'] . '/current');
        $r['log'] = [];
        $this->deploy($r);
        self::assertSame(
            ['rustpack: carry-forward from ' . realpath($r['base'] . '/releases/1/pub/static')],
            self::logged($r, static fn(string $l): bool => str_contains($l, 'carry-forward')),
            'releases folder next to a current link: the release before is carried forward'
        );
        self::assertSame(
            [],
            array_filter(
                (array) $r['log'],
                static fn(string $l): bool => preg_match('/deployer|capistrano/i', $l) === 1
            ),
            'no deploy tool is named'
        );
    }

    public function testOwnCommandWritesToItsOutput(): void
    {
        // rustpack:build writes what it says to the command's output (so -q silences it); the log is unchanged
        $said = [];
        $levels = ['normal' => OutputInterface::VERBOSITY_NORMAL, 'quiet' => OutputInterface::VERBOSITY_QUIET];
        foreach ($levels as $name => $level) {
            $r = $this->release(self::ON);
            $input = $this->createStub(InputInterface::class);
            $input->method('getOption')->willReturn('2');
            $output = new BufferedOutput($level);
            (new \ReflectionMethod(Build::class, 'execute'))->invoke(new Build($r['builder']), $input, $output);
            $lines = array_values(array_filter(explode("\n", preg_replace('/\d+\.\ds/', 'Ns', $output->fetch()))));
            $said[$name] = [$lines === (array) $r['log'], $lines === [], count((array) $r['log']) > 3];
        }
        self::assertSame(
            ['normal' => [true, false, true], 'quiet' => [false, true, true]],
            $said,
            'new: rustpack:build says through its own output what it logs; -q leaves the output empty, not the log'
        );
    }

    public function testTheProcessEnvironmentIsLeftAlone(): void
    {
        // the switches go to the binary only: a value this process holds stays, before and after the build
        putenv('RUSTPACK_SWITCHES=outer');
        $r = $this->release(self::ON + ['rustpack/admin/template_guard' => 1]);
        $this->deploy($r);
        self::assertSame(
            ['outer', 'template_guard=1,grid_data_once=0,grid_rows_early=0,pagebuilder_on_open=0'],
            [getenv('RUSTPACK_SWITCHES'), $r['binary']->more[0][0] ?? null],
            'new: a deploy leaves the process environment alone and hands the switches to the build'
        );
    }

    public function testDeveloperModeBuild(): void
    {
        // outside production rustpack:build fills pub/static, passes --dev-symlinks, stamps nothing
        $r = $this->release(self::ON + [SelfCheck::XML_ADMIN_ENABLED => 1, 'mode' => State::MODE_DEVELOPER]);
        $r['builder']->build([], true);
        $switches = 'template_guard=0,grid_data_once=0,grid_rows_early=0,pagebuilder_on_open=0';
        self::assertSame(
            [
                ['adminhtml', 'frontend'],
                [
                    'adminhtml Acme/backend en_US',
                    'frontend Acme/plain en_US',
                    'frontend Acme/store en_US,nl_NL',
                ],
                [[$switches, true], [$switches, true], [$switches, true]],
                [],
                [true, true, true],
            ],
            [
                $r['publisher']->areas,
                $r['binary']->builds,
                $r['binary']->more,
                glob($r['root'] . '/pub/static/frontend/*/*/*/rustpack/' . SelfCheck::STAMP_FILE),
                array_map(
                    static fn(string $c): bool => !empty($r['selfCheck']->context($c, false)['ok']),
                    ['adminhtml/Acme/backend/en_US', 'frontend/Acme/store/en_US', 'frontend/Acme/store/nl_NL']
                ),
            ],
            'new: developer mode: source files put in place per area, the binary follows links, no stamp, ready'
        );
        self::assertSame([], self::errors($r), 'new: developer mode: no error');

        // nothing changed: a second rustpack:build runs the binary zero times
        $r['binary']->builds = [];
        $r['builder']->build([], true);
        self::assertSame([], $r['binary']->builds, 'new: developer mode, nothing changed: nothing built');

        // a source file edited: what bundles it is built again, and the step-backs of what is rebuilt are cleared
        $r['stepBack']->record('frontend/Acme/store/en_US', 'nl', 'default', 'bundles-after-requirejs');
        $r['stepBack']->record('frontend/Acme/plain/en_US', 'nl', 'default', 'bundles-after-requirejs');
        touch($r['root'] . '/app/code/Vendor/Base/view/base/web/js/a.js', time() - 50);
        $r['selfCheck']->forget(); // a new request
        self::assertSame(
            'changed since rustpack:build: Vendor_Base/js/a.js',
            $r['selfCheck']->context('frontend/Acme/store/en_US')['reason'] ?? null,
            'new: developer mode, a source file edited: not ready, the file named'
        );
        $r['builder']->build([], true);
        self::assertSame(
            [
                ['adminhtml Acme/backend en_US', 'frontend Acme/store en_US,nl_NL'],
                ['nl|frontend/Acme/plain/en_US|default'],
                true,
            ],
            [
                $r['binary']->builds,
                array_keys($r['stepBack']->records()),
                !empty($r['selfCheck']->context('frontend/Acme/store/en_US')['ok']),
            ],
            'new: developer mode, a source file edited: rebuilt, its step-backs cleared, ready again'
        );
    }

    public function testDeveloperModeAfterAProductionBuild(): void
    {
        // a manifest without source files (built in production) is not used and is built again
        $r = $this->release(self::ON + ['mode' => State::MODE_DEVELOPER]);
        $r['binary']->sources = null;
        $r['builder']->build([], true);
        $r['binary']->sources = ['Vendor_Base/js/a.js'];
        $r['binary']->builds = [];
        $r['builder']->build([], true);
        self::assertSame(
            ['adminhtml Acme/backend en_US', 'frontend Acme/store en_US,nl_NL'],
            $r['binary']->builds,
            'new: developer mode: bundles without dev-sources.json count as not built'
        );
    }

    public function testDeveloperModeVersionFile(): void
    {
        // outside production the version file is written when missing, then kept; production never writes it
        $seen = [];
        foreach ([State::MODE_DEVELOPER, State::MODE_DEFAULT, State::MODE_PRODUCTION] as $mode) {
            $r = $this->release(self::ON + ['mode' => $mode, 'version-file' => 1]);
            $file = $r['root'] . '/pub/static/deployed_version.txt';
            $r['builder']->build([], true);
            $written = is_file($file) ? (string) file_get_contents($file) : null;
            touch($file, time() - 1000);
            $r['binary']->builds = [];
            $r['builder']->build([], true);
            clearstatcache();
            $seen[$mode] = [
                $written !== null && ctype_digit($written) && abs((int) $written - time()) < 60,
                is_file($file) && (string) file_get_contents($file) === $written && filemtime($file) < time() - 900,
                count($r['binary']->builds),
            ];
            if ($mode === State::MODE_PRODUCTION) {
                $seen[$mode][1] = $written;
            }
        }
        self::assertSame(
            [
                State::MODE_DEVELOPER => [true, true, 0],
                State::MODE_DEFAULT => [true, true, 0],
                State::MODE_PRODUCTION => [false, null, 3],
            ],
            $seen,
            'new: developer and default mode write a missing version file once and keep it; production does not'
        );
    }

    public function testProductionNeverPublishesNorPassesTheFlag(): void
    {
        $r = $this->deployedOn();
        $r['builder']->build([], true);
        self::assertSame(
            [[], [1, 1, 1], 2],
            [
                $r['publisher']->areas,
                array_map('count', $r['binary']->more),
                count(glob($r['root'] . '/pub/static/frontend/*/*/*/rustpack/' . SelfCheck::STAMP_FILE) ?: []),
            ],
            'unchanged: production never fills pub/static, never passes --dev-symlinks, stamps the storefront'
        );
    }
}
