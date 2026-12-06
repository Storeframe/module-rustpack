<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Model;

use Magento\Framework\Component\ComponentRegistrar;

/**
 * The rustpack binaries shipped inside this module: bin/rustpack-x86_64 and bin/rustpack-aarch64, builds
 * of the same source against glibc, each with its own .sha256. The newest glibc symbols they ask for
 * are those of 2.34, so the host needs glibc 2.34 or newer (rust/dev/release.sh).
 * The host's architecture picks one. The module
 * accepts exactly the version it ships with, and only when the chosen file's sha256 equals its pin.
 */
class Binary
{
    /** `rustpack --version` output this module release accepts. */
    public const ACCEPTED_VERSION = 'rustpack 0.10.5 (manifest format 1)';

    /** Manifest format this module reads. */
    public const MANIFEST_FORMAT = 1;

    /** The environment variable that hands the behaviour feature switches to `rustpack build`. */
    public const SWITCHES_ENV = 'RUSTPACK_SWITCHES';

    private const BUILD_TIMEOUT = 900;

    /**
     * @var string
     */
    private readonly string $machine;

    /**
     * @param ComponentRegistrar $componentRegistrar
     * @param string|null $machine `php_uname('m')` of the host; a value is for tests
     */
    public function __construct(
        private readonly ComponentRegistrar $componentRegistrar,
        ?string $machine = null
    ) {
        $this->machine = $machine ?? php_uname('m');
    }

    /**
     * The shipped build for this host.
     *
     * 'x86_64' (x86_64, amd64) or 'aarch64' (aarch64, arm64); null for any
     * other architecture.
     *
     * @return string|null
     */
    public function architecture(): ?string
    {
        return match (strtolower($this->machine)) {
            'x86_64', 'amd64' => 'x86_64',
            'aarch64', 'arm64' => 'aarch64',
            default => null,
        };
    }

    /**
     * Path of the shipped binary for this host's architecture.
     *
     * @return string
     */
    public function path(): string
    {
        return $this->componentRegistrar->getPath(ComponentRegistrar::MODULE, 'Storeframe_Rustpack')
            . '/bin/rustpack-' . ($this->architecture() ?? 'unsupported');
    }

    /**
     * Null when the binary is usable; otherwise why not.
     *
     * @return string|null
     */
    public function problem(): ?string
    {
        $arch = $this->architecture();
        if ($arch === null) {
            return sprintf('no rustpack build for architecture "%s" (supported: x86_64, aarch64)', $this->machine);
        }
        $bin = $this->path();
        if (!is_file($bin)) {
            return 'binary missing: ' . $bin;
        }
        if (!is_executable($bin)) {
            return 'binary not executable: ' . $bin;
        }
        $pinFile = $bin . '.sha256';
        $pin = is_file($pinFile) ? strtolower(trim((string) strtok((string) file_get_contents($pinFile), " \n"))) : '';
        if (!preg_match('/^[0-9a-f]{64}$/', $pin)) {
            return sprintf('bin/rustpack-%s.sha256 missing or invalid', $arch);
        }
        $actual = hash_file('sha256', $bin);
        if (!is_string($actual) || !hash_equals($pin, $actual)) {
            return sprintf('binary sha256 differs from bin/rustpack-%s.sha256', $arch);
        }
        $version = $this->version();
        if ($version !== self::ACCEPTED_VERSION) {
            return sprintf('binary version "%s" is not the accepted "%s"', (string) $version, self::ACCEPTED_VERSION);
        }
        return null;
    }

    /**
     * The `rustpack --version` output of the binary; null when no build fits or it fails.
     *
     * @return string|null
     */
    public function version(): ?string
    {
        if ($this->architecture() === null) {
            return null;
        }
        $r = $this->run(['--version'], 30);
        return $r['exit'] === 0 ? trim($r['stdout']) : null;
    }

    /**
     * Runs `rustpack build` (no shell). Returns exit code, stdout, stderr and seconds.
     * $previous: the previous release's pub/static, whose bundle files the build carries forward.
     * $switches: the behaviour feature switches (`name=1,name=0`), handed to the binary as
     * RUSTPACK_SWITCHES on top of this process's environment; null hands the environment as it is.
     * $devSymlinks: outside production mode, `--dev-symlinks`: the binary follows links in pub/static
     * into module, theme and library `web` folders only, and lists each bundle's source files.
     *
     * @param string $root
     * @param string $area
     * @param string $theme
     * @param string[] $locales
     * @param int $threads
     * @param string|null $previous
     * @param string|null $switches
     * @param bool $devSymlinks
     * @return array{exit:int, stdout:string, stderr:string, seconds:float}
     */
    public function build(
        string $root,
        string $area,
        string $theme,
        array $locales,
        int $threads,
        ?string $previous = null,
        ?string $switches = null,
        bool $devSymlinks = false
    ): array {
        $args = ['build', '--root', $root, '--area', $area, '--theme', $theme, '--threads', (string) max(1, $threads)];
        if ($devSymlinks) {
            $args[] = '--dev-symlinks';
        }
        if ($previous !== null) {
            $args[] = '--previous';
            $args[] = $previous;
        }
        foreach ($locales as $locale) {
            $args[] = '--locale';
            $args[] = $locale;
        }
        return $this->run($args, self::BUILD_TIMEOUT, $switches);
    }

    /**
     * Runs the binary with the given arguments (no shell) and collects its output.
     *
     * @param list<string> $args
     * @param int $timeout
     * @param string|null $switches
     * @return array{exit:int, stdout:string, stderr:string, seconds:float}
     */
    private function run(array $args, int $timeout, ?string $switches = null): array
    {
        $start = microtime(true);
        $spec = [0 => ['file', '/dev/null', 'r'], 1 => ['pipe', 'w'], 2 => ['pipe', 'w']];
        $env = null;
        if ($switches !== null) {
            // the whole environment of this process, with the switches set (an inherited value is replaced)
            $env = getenv();
            $env[self::SWITCHES_ENV] = $switches;
        }
        // phpcs:ignore Magento2.Security.InsecureFunction -- the module's own pinned binary, argument list, no shell
        $proc = proc_open([$this->path(), ...$args], $spec, $pipes, null, $env);
        if (!is_resource($proc)) {
            return ['exit' => -1, 'stdout' => '', 'stderr' => 'proc_open failed', 'seconds' => 0.0];
        }
        $out = '';
        $err = '';
        $exit = -1;
        try {
            stream_set_blocking($pipes[1], false);
            stream_set_blocking($pipes[2], false);
            while (true) {
                $read = [$pipes[1], $pipes[2]];
                $w = null;
                $e = null;
                // phpcs:ignore Generic.PHP.NoSilencedErrors -- a signal may interrupt the wait; false is handled
                if (@stream_select($read, $w, $e, 1) !== false) {
                    foreach ($read as $p) {
                        $chunk = (string) fread($p, 65536);
                        if ($p === $pipes[1]) {
                            $out .= $chunk;
                        } else {
                            $err .= $chunk;
                        }
                    }
                }
                // phpcs:ignore Magento2.Security.InsecureFunction -- status of the process started above
                $status = proc_get_status($proc);
                if (!$status['running']) {
                    $exit = (int) $status['exitcode'];
                    $out .= (string) stream_get_contents($pipes[1]);
                    $err .= (string) stream_get_contents($pipes[2]);
                    break;
                }
                if (microtime(true) - $start > $timeout) {
                    // phpcs:ignore Magento2.Security.InsecureFunction -- stops the process above after its time limit
                    proc_terminate($proc, 9);
                    $err .= "\nkilled after {$timeout}s";
                    break;
                }
            }
        } finally {
            // phpcs:ignore Magento2.Security.InsecureFunction -- status of the process started above
            if (proc_get_status($proc)['running']) {
                // left early (an error): stop it, or proc_close() would wait for it
                // phpcs:ignore Magento2.Security.InsecureFunction -- stops the process started above
                proc_terminate($proc, 9);
            }
            fclose($pipes[1]);
            fclose($pipes[2]);
            // phpcs:ignore Magento2.Security.InsecureFunction -- releases the process started above
            proc_close($proc);
        }
        return ['exit' => $exit, 'stdout' => $out, 'stderr' => $err, 'seconds' => microtime(true) - $start];
    }
}
