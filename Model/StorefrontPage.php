<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Model;

use Magento\Framework\App\CacheInterface;
use Magento\Framework\Lock\LockManagerInterface;

/**
 * What a storefront page needs from its context's manifest, read cheaply. A request never decodes
 * the whole manifest and never hashes a bundle: the deploy checked every file and left a stamp
 * (SelfCheck::stamp), and the cache holds, per deploy version and context,
 *  - the index: whether the context is usable, and the names of its handle bundles;
 *  - one entry per page type (the page's handles that have a bundle): core and those bundles only.
 * Every entry carries SelfCheck::CACHE_TAG, so a build that changes the files removes them.
 * A missing entry is built by one request at a time (lock); the others get nothing meanwhile and
 * their page loads the normal way.
 * Outside production mode nothing is cached: every request asks the self-check, which compares the
 * files the build examined by size and modification time, so an edit is never hidden behind a bundle.
 */
class StorefrontPage
{
    private const CACHE_PREFIX = 'storeframe_rustpack_page_';
    private const CACHE_LIFETIME = 86400;
    private const LOCK_NAME = 'storeframe_rustpack_page';

    /**
     * @param SelfCheck $selfCheck
     * @param CacheInterface $cache
     * @param LockManagerInterface $lockManager
     */
    public function __construct(
        private readonly SelfCheck $selfCheck,
        private readonly CacheInterface $cache,
        private readonly LockManagerInterface $lockManager
    ) {
    }

    /**
     * ['requirejs' => file, 'fallback' => bool, 'features' => ['preload' => bool],
     * 'selected' => [manifest key => bundle]] with `core` first, then the page's handles that have
     * a bundle, in the page's order; null when the page gets no bundles.
     *
     * @param string $context
     * @param array<int,mixed> $handles the page's layout handles
     * @return array<string, mixed>|null
     */
    public function get(string $context, array $handles): ?array
    {
        if ($this->selfCheck->developerMode()) {
            $full = $this->selfCheck->verifiedContext($context);
            if (empty($full['ok'])) {
                return null;
            }
            $keys = array_values(array_intersect(
                array_map('strval', $handles),
                array_map('strval', array_keys((array) ($full['handles'] ?? [])))
            ));
            return $this->page($full, $keys);
        }
        $version = $this->selfCheck->deployedVersion();
        if ($version === '') {
            return null;
        }
        $base = $context . '|' . $version;
        $index = $this->read('i|' . $base) ?? $this->build($base, $context, null);
        if (empty($index['ok'])) {
            return null;
        }
        $keys = array_values(array_intersect(array_map('strval', $handles), (array) $index['handles']));
        return $this->read('p|' . $base . '|' . implode(',', $keys)) ?? $this->build($base, $context, $keys);
    }

    /**
     * Builds and stores the index ($keys null) or one page entry, one request at a time.
     *
     * @param string $base
     * @param string $context
     * @param string[]|null $keys
     * @return array<string, mixed>|null
     */
    private function build(string $base, string $context, ?array $keys): ?array
    {
        if (!$this->lockManager->lock(self::LOCK_NAME, 0)) {
            return null;
        }
        try {
            $full = $this->read('f|' . $base);
            if ($full === null) {
                $full = $this->selfCheck->verifiedContext($context);
                $this->write('f|' . $base, $full);
                $this->write('i|' . $base, [
                    'ok' => !empty($full['ok']),
                    'handles' => array_map('strval', array_keys((array) ($full['handles'] ?? [])))
                ]);
            }
            if ($keys === null) {
                return [
                    'ok' => !empty($full['ok']),
                    'handles' => array_map('strval', array_keys((array) ($full['handles'] ?? [])))
                ];
            }
            if (empty($full['ok'])) {
                return null;
            }
            $page = $this->page($full, $keys);
            $this->write('p|' . $base . '|' . implode(',', $keys), $page);
            return $page;
        } finally {
            $this->lockManager->unlock(self::LOCK_NAME);
        }
    }

    /**
     * The page entry of a usable checked manifest: core and the bundles of `$keys`, in that order.
     *
     * @param array<string,mixed> $full
     * @param string[] $keys
     * @return array<string, mixed>
     */
    private function page(array $full, array $keys): array
    {
        $selected = ['core' => $full['core']];
        foreach ($keys as $key) {
            if (isset($full['handles'][$key])) {
                $selected[$key] = $full['handles'][$key];
            }
        }
        return ['requirejs' => $full['requirejs'] ?? '', 'fallback' => !empty($full['fallback']),
            'features' => ['preload' => !empty($full['features']['preload'])], 'selected' => $selected];
    }

    /**
     * The cached entry stored under $id, or null.
     *
     * @param string $id
     * @return array<string, mixed>|null
     */
    private function read(string $id): ?array
    {
        $raw = (string) $this->cache->load(self::CACHE_PREFIX . hash('sha256', $id));
        $data = $raw !== '' ? json_decode($raw, true) : null;
        return is_array($data) ? $data : null;
    }

    /**
     * Stores $data in the cache under $id.
     *
     * @param string $id
     * @param array<string,mixed> $data
     * @return void
     */
    private function write(string $id, array $data): void
    {
        $this->cache->save(
            (string) json_encode($data),
            self::CACHE_PREFIX . hash('sha256', $id),
            [SelfCheck::CACHE_TAG],
            self::CACHE_LIFETIME
        );
    }
}
