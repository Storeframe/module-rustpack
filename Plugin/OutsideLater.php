<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Plugin;

use Magento\Framework\App\Config\ScopeConfigInterface;
use Magento\Framework\Filesystem\Driver\File;
use Magento\Framework\Module\Dir;
use Magento\Framework\Module\Dir\Reader;
use Magento\Framework\View\Helper\SecureHtmlRenderer;
use Magento\Framework\View\Page\Config\Renderer;
use Magento\Store\Model\ScopeInterface;
use Psr\Log\LoggerInterface;

/**
 * Storefront only (etc/frontend/di.xml). While `rustpack/storefront/outside_later` is on for the
 * store view, prints view/frontend/web/js/outside-later.js inline in front of the rendered head
 * content, so it runs before every script that could load one from another host. Independent of
 * the bundles. Any failure leaves the head as it is.
 */
class OutsideLater
{
    public const XML_OUTSIDE_LATER = 'rustpack/storefront/outside_later';
    private const SCRIPT = 'frontend/web/js/outside-later.js';

    /**
     * @param ScopeConfigInterface $scopeConfig
     * @param Reader $moduleReader
     * @param File $file
     * @param SecureHtmlRenderer $secureRenderer
     * @param LoggerInterface $logger
     */
    public function __construct(
        private readonly ScopeConfigInterface $scopeConfig,
        private readonly Reader $moduleReader,
        private readonly File $file,
        private readonly SecureHtmlRenderer $secureRenderer,
        private readonly LoggerInterface $logger
    ) {
    }

    /**
     * Puts the inline script in front of the head content.
     *
     * @param Renderer $subject
     * @param mixed $result
     * @return mixed
     */
    public function afterRenderHeadContent(Renderer $subject, $result)
    {
        if (!is_string($result)
            || !$this->scopeConfig->isSetFlag(self::XML_OUTSIDE_LATER, ScopeInterface::SCOPE_STORE)
        ) {
            return $result;
        }
        try {
            $path = $this->moduleReader->getModuleDir(Dir::MODULE_VIEW_DIR, 'Storeframe_Rustpack')
                . '/' . self::SCRIPT;
            $script = trim($this->file->fileGetContents($path));
            if ($script === '') {
                return $result;
            }
            return $this->secureRenderer->renderTag('script', [], $script, false) . "\n" . $result;
        } catch (\Throwable $e) {
            $this->logger->error('rustpack: outside-later script not added: ' . $e->getMessage());
            return $result;
        }
    }
}
