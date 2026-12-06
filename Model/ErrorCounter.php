<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Model;

use Magento\Framework\App\CacheInterface;
use Magento\Framework\App\Filesystem\DirectoryList;
use Magento\Framework\Filesystem;
use Magento\Framework\Lock\LockManagerInterface;

/**
 * Admin fallback events, counted per UTC day in the Magento cache. Keys are fixed: event type
 * (404, a, b) x bundle name from the current manifest ('core' or the layout handle), plus one
 * counter per module id, and only for ids that the reported bundle of the current manifest lists.
 * No free text is stored. Updates run under a lock: the main page and the Page Builder stage
 * iframe report the same event at the same moment.
 */
class ErrorCounter
{
    public const TRIGGERS = ['404', 'a', 'b'];

    private const CACHE_PREFIX = 'storeframe_rustpack_report_';
    private const CACHE_LIFETIME = 691200; // 8 days
    private const MAX_IDS = 400;
    private const LOCK_NAME = 'storeframe_rustpack_report';
    private const LOCK_TIMEOUT = 1;

    /**
     * @param CacheInterface $cache
     * @param SelfCheck $selfCheck
     * @param Filesystem $filesystem
     * @param LockManagerInterface $lockManager
     */
    public function __construct(
        private readonly CacheInterface $cache,
        private readonly SelfCheck $selfCheck,
        private readonly Filesystem $filesystem,
        private readonly LockManagerInterface $lockManager
    ) {
    }

    /**
     * Counts one event when every input matches the current manifest of $context; returns whether it was counted.
     *
     * @param string $context
     * @param string $bundleId
     * @param string $trigger
     * @param mixed $ids
     * @return bool
     */
    public function record(string $context, string $bundleId, string $trigger, $ids): bool
    {
        if (!in_array($trigger, self::TRIGGERS, true)
            || !str_starts_with($context, 'adminhtml/') || !preg_match(SelfCheck::CONTEXT_PATTERN, $context)
            || str_contains($context, '..')
            || !is_array($ids) || count($ids) > self::MAX_IDS
        ) {
            return false;
        }
        // only deployed contexts reach the self-check (no cache entries for made-up names)
        if (!$this->filesystem->getDirectoryRead(DirectoryList::STATIC_VIEW)
            ->isFile($context . '/rustpack/manifest.json')
        ) {
            return false;
        }
        $check = $this->selfCheck->context($context);
        if (empty($check['ok'])) {
            return false;
        }
        $name = null;
        $modules = [];
        if (is_array($check['core'] ?? null) && ($check['core']['id'] ?? null) === $bundleId) {
            $name = 'core';
            $modules = $check['core']['modules'];
        } else {
            foreach ((array) ($check['handles'] ?? []) as $handle => $bundle) {
                if (is_array($bundle) && ($bundle['id'] ?? null) === $bundleId) {
                    $name = (string) $handle;
                    $modules = $bundle['modules'];
                    break;
                }
            }
        }
        if ($name === null) {
            return false;
        }
        $listed = array_flip(array_map('strval', (array) $modules));
        if (!$this->lockManager->lock(self::LOCK_NAME, self::LOCK_TIMEOUT)) {
            return false;
        }
        try {
            $key = self::CACHE_PREFIX . gmdate('Ymd');
            $day = $this->load($key);
            $event = $trigger . ' ' . $name;
            $day['events'][$event] = ($day['events'][$event] ?? 0) + 1;
            foreach (array_unique(array_filter($ids, 'is_string')) as $id) {
                if (isset($listed[$id])) {
                    $day['ids'][$id] = ($day['ids'][$id] ?? 0) + 1;
                }
            }
            $this->cache->save((string) json_encode($day), $key, [], self::CACHE_LIFETIME);
        } finally {
            $this->lockManager->unlock(self::LOCK_NAME);
        }
        return true;
    }

    /**
     * The counters of one UTC day.
     *
     * @param string $ymd
     * @return array{events: array<string, int>, ids: array<string, int>}
     */
    public function day(string $ymd): array
    {
        return $this->load(self::CACHE_PREFIX . $ymd);
    }

    /**
     * Reads the counters stored under one cache key.
     *
     * @param string $key
     * @return array{events: array<string, int>, ids: array<string, int>}
     */
    private function load(string $key): array
    {
        $raw = (string) $this->cache->load($key);
        $data = $raw !== '' ? json_decode($raw, true) : null;
        return [
            'events' => array_map('intval', array_filter((array) ($data['events'] ?? []), 'is_int')),
            'ids' => array_map('intval', array_filter((array) ($data['ids'] ?? []), 'is_int')),
        ];
    }
}
