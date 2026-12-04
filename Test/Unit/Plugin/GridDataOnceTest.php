<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Test\Unit\Plugin;

use Magento\Framework\View\Asset\File\FallbackContext;
use Magento\Framework\View\Asset\Repository as AssetRepository;
use Magento\Framework\View\Element\UiComponent\ContextInterface;
use Magento\Framework\View\Element\UiComponent\ContentType\ContentTypeFactory;
use Magento\Framework\View\Element\UiComponent\DataProvider\DataProviderInterface;
use Magento\Ui\Component\Listing;
use PHPUnit\Framework\TestCase;
use Psr\Log\LoggerInterface;
use Storeframe\Rustpack\Model\SelfCheck;
use Storeframe\Rustpack\Plugin\GridDataOnce;

/**
 * Plugin/GridDataOnce.php: which listings the feature applies to.
 */
class GridDataOnceTest extends TestCase
{
    /**
     * Whether the feature applies to a stock listing, and how often the context was checked.
     *
     * @param bool $admin
     * @param bool $switch
     * @param bool $applied
     * @param array<string, mixed> $config the data provider's config
     * @param array<string, array<string, mixed>> $definitions the page's component definitions
     * @return array{0: bool, 1: int}
     */
    private function applies(
        bool $admin,
        bool $switch,
        bool $applied,
        array $config = ['component' => GridDataOnce::PROVIDER],
        array $definitions = []
    ): array {
        $selfCheck = $this->getMockBuilder(SelfCheck::class)
            ->disableOriginalConstructor()
            ->onlyMethods(['isAdminEnabled', 'switches', 'settingsProblem', 'context'])
            ->getMock();
        $selfCheck->method('isAdminEnabled')->willReturn($admin);
        $selfCheck->method('switches')->willReturn(
            array_replace(array_fill_keys(SelfCheck::TRANSFORMS, true), [GridDataOnce::NAME => $switch])
        );
        $selfCheck->method('settingsProblem')->willReturn(null);
        $checks = 0;
        $selfCheck->method('context')->willReturnCallback(static function () use (&$checks, $applied): array {
            $checks++;
            return ['ok' => true, 'transforms' => [GridDataOnce::NAME => ['applied' => $applied]]];
        });
        $static = $this->createStub(FallbackContext::class);
        $static->method('getPath')->willReturn('adminhtml/Magento/backend/en_US');
        $assets = $this->createStub(AssetRepository::class);
        $assets->method('getStaticViewFileContext')->willReturn($static);
        $provider = $this->createStub(DataProviderInterface::class);
        $provider->method('getConfigData')->willReturn($config);
        $context = $this->createStub(ContextInterface::class);
        $context->method('getDataProvider')->willReturn($provider);
        $context->method('getComponentsDefinitions')->willReturn($definitions);
        $plugin = new GridDataOnce($selfCheck, $assets, $this->createStub(LoggerInterface::class));
        $listing = new Listing($context, [], [], $this->createStub(ContentTypeFactory::class));
        return [$plugin->applies($listing), $checks];
    }

    /**
     * A data source that names its JS component in `js_config` (the older listing XML) instead of
     * in the data provider's config: the page then carries it as the `dataSource` definition.
     */
    public function testOldStyleDataSourceIsRecognisedByItsDefinition(): void
    {
        $stock = ['component' => GridDataOnce::PROVIDER];
        $cases = [
            'definition is the stock provider' => [[], ['dataSource' => $stock]],
            'definition is another provider' => [[], ['dataSource' => ['component' => 'Vendor_Module/js/provider']]],
            'definition carries more than the component' => [
                [],
                ['dataSource' => $stock + ['links' => ['data' => 'x:y']]],
            ],
            'no definition' => [[], []],
            'definition of another component only' => [[], ['listing' => $stock]],
            'config names another provider, definition the stock one' => [
                ['component' => 'Vendor_Module/js/provider'],
                ['dataSource' => $stock],
            ],
            'old style with links in the provider config' => [
                ['links' => ['data' => 'x:y']],
                ['dataSource' => $stock],
            ],
            'config names the stock provider, definition another one' => [
                $stock,
                ['dataSource' => ['component' => 'Vendor_Module/js/provider']],
            ],
        ];
        $seen = [];
        foreach ($cases as $name => [$config, $definitions]) {
            $seen[$name] = $this->applies(true, true, true, $config, $definitions)[0];
        }
        self::assertSame(
            [
                'definition is the stock provider' => true,
                'definition is another provider' => false,
                'definition carries more than the component' => false,
                'no definition' => false,
                'definition of another component only' => false,
                'config names another provider, definition the stock one' => false,
                'old style with links in the provider config' => false,
                'config names the stock provider, definition another one' => true,
            ],
            $seen
        );
    }
}
