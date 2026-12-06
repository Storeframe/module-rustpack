<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Model;

use Magento\Framework\App\CacheInterface;
use Magento\Framework\Lock\LockManagerInterface;
use Magento\Framework\ObjectManager\ResetAfterRequestInterface;

/**
 * Storefront step-backs: page types on which the final-response check found rustpack's output
 * changed. Kept per static context, store view and manifest key (`core` or a layout handle of the
 * manifest, never a request-specific handle) in the Magento cache, under the deploy version: the
 * next deploy starts clean. While a record exists that page type gets no injection.
 * Only fixed words are stored (ResponseCheck::REASONS), no text from a page.
 * Outside production mode the deploy version stays the same, so `rustpack:build` clears the records
 * of a context it builds again.
 */
class StepBack implements ResetAfterRequestInterface
{
    private const CACHE_PREFIX = 'storeframe_rustpack_stepback_';
    private const CACHE_LIFETIME = 2592000; // 30 days; a new deploy version is a new key
    private const MAX_RECORDS = 500;
    private const LOCK_NAME = 'storeframe_rustpack_stepback';
    private const LOCK_TIMEOUT = 1;
    private const NAME = '#^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}\z#';

    /** @var array<string, array<string, array{reason: string, count: int, first: int, last: int}>> by cache key */
    private array $memo = [];

    /**
     * @param CacheInterface $cache
     * @param SelfCheck $selfCheck
     * @param LockManagerInterface $lockManager
     */
    public function __construct(
        private readonly CacheInterface $cache,
        private readonly SelfCheck $selfCheck,
        private readonly LockManagerInterface $lockManager
    ) {
    }

    /**
     * Why this page type is stepped back for this deploy, or null.
     *
     * @param string $context
     * @param string $store
     * @param string $key
     * @return string|null
     */
    public function reason(string $context, string $store, string $key): ?string
    {
        return $this->records()[$store . '|' . $context . '|' . $key]['reason'] ?? null;
    }

    /**
     * Records one failed check; returns whether it was stored.
     *
     * @param string $context
     * @param string $store
     * @param string $key
     * @param string $reason
     * @return bool
     */
    public function record(string $context, string $store, string $key, string $reason): bool
    {
        if (!in_array($reason, ResponseCheck::REASONS, true)
            || !str_starts_with($context, 'frontend/') || !preg_match(SelfCheck::CONTEXT_PATTERN, $context)
            || str_contains($context, '..')
            || !preg_match(self::NAME, $store) || !preg_match(self::NAME, $key)
        ) {
            return false;
        }
        $cacheKey = $this->cacheKey();
        if ($cacheKey === null || !$this->lockManager->lock(self::LOCK_NAME, self::LOCK_TIMEOUT)) {
            return false;
        }
        try {
            unset($this->memo[$cacheKey]);
            $records = $this->records();
            $id = $store . '|' . $context . '|' . $key;
            $now = time();
            if (!isset($records[$id]) && count($records) >= self::MAX_RECORDS) {
                return false;
            }
            $records[$id] = [
                'reason' => $records[$id]['reason'] ?? $reason,
                'count' => ($records[$id]['count'] ?? 0) + 1,
                'first' => $records[$id]['first'] ?? $now,
                'last' => $now,
            ];
            $this->cache->save((string) json_encode($records), $cacheKey, [], self::CACHE_LIFETIME);
            $this->memo[$cacheKey] = $records;
        } finally {
            $this->lockManager->unlock(self::LOCK_NAME);
        }
        return true;
    }

    /**
     * Removes the records of one context (every store view and page type) for the current deploy version.
     *
     * @param string $context
     * @return void
     */
    public function clear(string $context): void
    {
        $cacheKey = $this->cacheKey();
        if ($cacheKey === null || !$this->lockManager->lock(self::LOCK_NAME, self::LOCK_TIMEOUT)) {
            return;
        }
        try {
            unset($this->memo[$cacheKey]);
            $records = $this->records();
            $left = array_filter(
                $records,
                static fn(string $id): bool => (explode('|', $id, 3)[1] ?? '') !== $context,
                ARRAY_FILTER_USE_KEY
            );
            if (count($left) !== count($records)) {
                $this->cache->save((string) json_encode($left), $cacheKey, [], self::CACHE_LIFETIME);
                $this->memo[$cacheKey] = $left;
            }
        } finally {
            $this->lockManager->unlock(self::LOCK_NAME);
        }
    }

    /**
     * Every record of the current deploy version, `<store>|<context>|<key>` => record.
     *
     * @return array<string, array{reason: string, count: int, first: int, last: int}>
     */
    public function records(): array
    {
        $cacheKey = $this->cacheKey();
        if ($cacheKey === null) {
            return [];
        }
        if (isset($this->memo[$cacheKey])) {
            return $this->memo[$cacheKey];
        }
        $raw = (string) $this->cache->load($cacheKey);
        $data = $raw !== '' ? json_decode($raw, true) : null;
        $records = [];
        foreach (is_array($data) ? $data : [] as $id => $r) {
            if (is_string($id) && is_array($r) && in_array($r['reason'] ?? null, ResponseCheck::REASONS, true)) {
                $records[$id] = ['reason' => (string) $r['reason'], 'count' => (int) ($r['count'] ?? 1),
                    'first' => (int) ($r['first'] ?? 0), 'last' => (int) ($r['last'] ?? 0)];
            }
        }
        return $this->memo[$cacheKey] = $records;
    }

    /**
     * The cache key for the current deploy version, or null when no version is known.
     *
     * @return string|null
     */
    private function cacheKey(): ?string
    {
        $version = $this->selfCheck->deployedVersion();
        return $version === '' ? null : self::CACHE_PREFIX . hash('sha256', $version);
    }

    /**
     * @inheritdoc
     */
    public function _resetState(): void
    {
        $this->memo = [];
    }
}
