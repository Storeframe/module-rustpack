<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Observer;

use Magento\Framework\App\Response\Http as HttpResponse;
use Magento\Framework\Event\Observer;
use Magento\Framework\Event\ObserverInterface;
use Psr\Log\LoggerInterface;
use Storeframe\Rustpack\Model\PageState;
use Storeframe\Rustpack\Model\ResponseCheck;
use Storeframe\Rustpack\Model\StepBack;

/**
 * Storefront only (etc/frontend/events.xml, `controller_front_send_response_before`). On a page
 * that got the storefront injection, checks the response about to be sent: is rustpack's output
 * still what was written (Model/ResponseCheck)? If not, the reason is recorded for the page's
 * manifest key and store view, and that page type gets no injection until the next deploy
 * (Model/StepBack). The response itself is never changed.
 * It runs after every result plugin, but not after plugins on the response's own send, nor after
 * other observers of this event; a page served from a reverse-proxy cache never reaches PHP. Those
 * cases are left to the browser guard in fallback.js.
 */
class CheckResponse implements ObserverInterface
{
    /**
     * Constructor.
     *
     * @param PageState $pageState
     * @param ResponseCheck $responseCheck
     * @param StepBack $stepBack
     * @param LoggerInterface $logger
     */
    public function __construct(
        private readonly PageState $pageState,
        private readonly ResponseCheck $responseCheck,
        private readonly StepBack $stepBack,
        private readonly LoggerInterface $logger
    ) {
    }

    /**
     * @inheritdoc
     */
    public function execute(Observer $observer): void
    {
        $page = $this->pageState->get();
        if ($page === null) {
            return;
        }
        try {
            $response = $observer->getEvent()->getData('response');
            if (!$response instanceof HttpResponse || (int) $response->getHttpResponseCode() !== 200) {
                return;
            }
            $type = $response->getHeader('Content-Type');
            // a header that is not set comes back as false
            if (is_object($type) && stripos((string) $type->getFieldValue(), 'text/html') === false) {
                return;
            }
            $body = (string) $response->getBody();
            // the rendered page is not what is sent (a redirect, a file, a fragment): nothing to check
            if ($body === '' || stripos($body, '<head') === false) {
                return;
            }
            $reason = $this->responseCheck->problem(
                $body,
                $page['bundles'],
                $page['requirejs'],
                $page['fallback'],
                $page['config']
            );
            if ($reason !== null && $this->stepBack->record($page['context'], $page['store'], $page['page'], $reason)) {
                $this->logger->warning(sprintf(
                    'rustpack: storefront step-back, %s on %s (store view %s, page type %s) until the next deploy',
                    $reason,
                    $page['context'],
                    $page['store'],
                    $page['page']
                ));
            }
        } catch (\Throwable $e) {
            $this->logger->error('rustpack: response check skipped: ' . $e->getMessage());
        }
    }
}
