<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Plugin;

use Magento\Framework\View\Asset\Repository as AssetRepository;
use Magento\Framework\View\Element\UiComponentInterface;
use Magento\Framework\View\Layout\Generic;
use Magento\Ui\Component\Listing;
use Psr\Log\LoggerInterface;
use Storeframe\Rustpack\Model\SelfCheck;

/**
 * Behaviour feature `grid_data_once` (admin, etc/adminhtml/di.xml). While a page builds a UI
 * component (Generic::build), a listing whose data source is the stock grid provider gets empty
 * rows instead of its data provider's rows: that provider clears the page's rows and requests
 * them again (mui/index/render, which is not built here and keeps its data). The provider is
 * named in the data provider's config or, in the older listing XML, in the data source's
 * `js_config`. Acts only when the
 * switch is on and the deploy proved this theme's provider file is the stock one, not a mixin
 * target (manifest `transforms.grid_data_once.applied`).
 */
class GridDataOnce
{
    public const NAME = 'grid_data_once';
    public const PROVIDER = 'Magento_Ui/js/grid/provider';

    /** @var int */
    private int $building = 0;

    /**
     * @param SelfCheck $selfCheck
     * @param AssetRepository $assetRepository
     * @param LoggerInterface $logger
     */
    public function __construct(
        private readonly SelfCheck $selfCheck,
        private readonly AssetRepository $assetRepository,
        private readonly LoggerInterface $logger
    ) {
    }

    /**
     * Counts the UI component builds that are running while $proceed builds $component.
     *
     * @param Generic $subject
     * @param callable $proceed
     * @param UiComponentInterface $component
     * @return array<string, mixed>
     */
    public function aroundBuild(Generic $subject, callable $proceed, UiComponentInterface $component): array
    {
        $this->building++;
        try {
            return $proceed($component);
        } finally {
            $this->building--;
        }
    }

    /**
     * Empty rows while a build runs and the feature applies; the provider's data otherwise.
     *
     * @param Listing $subject
     * @param callable $proceed
     * @return array<string, mixed>
     */
    public function aroundGetDataSourceData(Listing $subject, callable $proceed): array
    {
        if ($this->building > 0 && $this->applies($subject)) {
            return ['data' => ['items' => [], 'totalRecords' => 0]];
        }
        return $proceed();
    }

    /**
     * Whether the feature applies to this listing.
     *
     * The listing is a plain Listing whose data source the stock provider renders, with no links
     * that could hand the page's rows to another component, and the feature is active here.
     *
     * @param Listing $listing
     * @return bool
     */
    public function applies(Listing $listing): bool
    {
        try {
            // the switches first: what transformActive() would refuse anyway costs no context check
            if (!$this->selfCheck->isAdminEnabled() || empty($this->selfCheck->switches()[self::NAME])) {
                return false;
            }
            $class = get_class($listing);
            if ($class !== Listing::class && $class !== Listing::class . '\Interceptor') {
                return false;
            }
            $config = $listing->getContext()->getDataProvider()->getConfigData();
            $component = $config['component'] ?? $this->definedComponent($listing);
            if ($component !== self::PROVIDER) {
                return false;
            }
            foreach (['exports', 'links', 'listens'] as $key) {
                if (!empty($config[$key])) {
                    return false;
                }
            }
            if ($this->selfCheck->settingsProblem() !== null) {
                return false;
            }
            $context = $this->assetRepository->getStaticViewFileContext()->getPath();
            if (!preg_match('#^adminhtml/[A-Za-z0-9_]+/[A-Za-z0-9_.-]+/[A-Za-z]{2,3}_[A-Za-z0-9]{2,4}\z#', $context)) {
                return false;
            }
            return $this->selfCheck->transformActive($this->selfCheck->context($context), self::NAME);
        } catch (\Throwable $e) {
            $this->logger->error('rustpack: grid_data_once skipped: ' . $e->getMessage());
            return false;
        }
    }

    /**
     * The JS component of a data source that names it in `js_config` (the older listing XML).
     *
     * The page then carries it as the `dataSource` definition, which the browser uses when the
     * data provider's config names no component. Only a definition that holds the component and
     * nothing else counts: anything more could change what the provider does with the rows.
     *
     * @param Listing $listing
     * @return string|null
     */
    private function definedComponent(Listing $listing): ?string
    {
        $definition = $listing->getContext()->getComponentsDefinitions()['dataSource'] ?? null;
        if (!is_array($definition) || array_keys($definition) !== ['component']) {
            return null;
        }
        return is_string($definition['component']) ? $definition['component'] : null;
    }
}
