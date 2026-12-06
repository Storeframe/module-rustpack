<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Test\Unit\Model;

use PHPUnit\Framework\TestCase;
use Storeframe\Rustpack\Model\SelfCheck;

/**
 * Model/SelfCheck.php: the one pattern of a context (`<area>/<Vendor>/<theme>/<locale>`) that the
 * error counter, the step-backs, the grid plugin and the injection all use; each adds its own area.
 */
class SelfCheckContextPatternTest extends TestCase
{
    /**
     * Whether the pattern takes `$context` as a whole context.
     *
     * @param string $context
     * @return bool
     */
    private static function isContext(string $context): bool
    {
        return preg_match(SelfCheck::CONTEXT_PATTERN, $context) === 1;
    }

    public function testAContext(): void
    {
        self::assertTrue(self::isContext('adminhtml/Acme/backend/en_US'));
        self::assertTrue(self::isContext('frontend/Acme/store-2.0/sr_Cyrl'));
        self::assertFalse(self::isContext('base/Acme/store/en_US'), 'not an area with pages');
        preg_match(SelfCheck::CONTEXT_PATTERN, 'frontend/Acme/store/en_US', $m);
        self::assertSame(['frontend', 'Acme', 'store', 'en_US'], array_slice($m, 1), 'area, vendor, theme, locale');
    }

    public function testNothingBeforeOrAfterIt(): void
    {
        foreach ([
            "adminhtml/Acme/backend/en_US\n" => 'a line end after it',
            'adminhtml/Acme/backend/en_US/' => 'a slash after it',
            'x/adminhtml/Acme/backend/en_US' => 'a folder before it',
            'adminhtml/Acme/back end/en_US' => 'a space in the theme',
            'adminhtml/Acme/backend/english' => 'not a locale',
            'adminhtml/Acme/en_US' => 'a part missing',
        ] as $context => $why) {
            self::assertFalse(self::isContext($context), $why);
        }
    }

    public function testThePartsAtTheEndOfAnAddress(): void
    {
        self::assertSame(
            1,
            preg_match(
                '#/' . SelfCheck::CONTEXT_PARTS . '/?\\z#',
                'https://shop.test/static/version7/frontend/Acme/store/nl_NL/',
                $m
            )
        );
        self::assertSame(['frontend', 'Acme', 'store', 'nl_NL'], array_slice($m, 1));
    }
}
