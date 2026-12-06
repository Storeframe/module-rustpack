<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Observer;

use Magento\Backend\Model\Auth\Session as AuthSession;
use Magento\Framework\App\ActionFlag;
use Magento\Framework\App\ActionInterface;
use Magento\Framework\App\Request\Http as HttpRequest;
use Magento\Framework\App\Response\Http as HttpResponse;
use Magento\Framework\Event\Observer;
use Magento\Framework\Event\ObserverInterface;
use Magento\Framework\View\LayoutInterface;
use Magento\Framework\View\Model\Layout\Merge;
use Storeframe\Rustpack\Model\PrerenderGuard;
use Storeframe\Rustpack\Model\PrerenderMessages;
use Storeframe\Rustpack\Model\SelfCheck;

/**
 * Switch rustpack/admin/prerender. A top-level request the browser marks as a prerender runs only
 * when the matched action is GET-only by its declared interfaces, has a page layout of its own (a
 * layout update that is not Magento's own Merge counts as none),
 * the admin is signed in and no one-time message waits in the session (a sticky notice is not
 * one: no page render removes it). Otherwise: empty 409, the action never runs, nothing is
 * consumed, and what this request added to the session's messages is taken back (Model/
 * PrerenderMessages; other predispatch observers run before and after this one). Runs again for
 * every forwarded action.
 */
class GuardPrerender implements ObserverInterface
{
    public const HEADER = 'X-Rustpack-Prerender';
    /**
     * The status of a refusal. Not a 2xx: the browser keeps a successful answer and uses it for the
     * real click (a 204 left the click dead); a failed one is dropped and the click loads normally.
     * 409 because what stands in front of a shop rarely acts on it: ban and rate-limit rules usually
     * count 401, 403, 404 and 429, monitoring counts 5xx, and a web server or proxy replaces the body
     * of the common error codes with its own page. Browsers do not retry it by themselves (as they
     * may 408, 421, 425).
     */
    public const REFUSED = 409;

    /**
     * Constructor.
     *
     * @param SelfCheck $selfCheck
     * @param PrerenderGuard $guard
     * @param ActionFlag $actionFlag
     * @param HttpResponse $response
     * @param AuthSession $authSession
     * @param PrerenderMessages $messages
     * @param LayoutInterface $layout
     */
    public function __construct(
        private readonly SelfCheck $selfCheck,
        private readonly PrerenderGuard $guard,
        private readonly ActionFlag $actionFlag,
        private readonly HttpResponse $response,
        private readonly AuthSession $authSession,
        private readonly PrerenderMessages $messages,
        private readonly LayoutInterface $layout
    ) {
    }

    /**
     * @inheritdoc
     */
    public function execute(Observer $observer): void
    {
        $request = $observer->getEvent()->getData('request');
        if (!$request instanceof HttpRequest || !$this->selfCheck->isPrerenderEnabled()) {
            return;
        }
        $header = static fn(string $name): ?string => is_string($v = $request->getHeader($name)) ? $v : null;
        if (!$this->guard->isPrerender($header('Sec-Purpose'), $header('Sec-Fetch-Dest'))) {
            return;
        }
        try {
            $action = $observer->getEvent()->getData('controller_action');
            $reason = !$this->authSession->isLoggedIn() ? 'no-session' : $this->guard->refusal(
                is_object($action) ? array_values(class_implements($action) ?: []) : [],
                $this->pageLayout($request),
                $this->messages->pending()
            );
        } catch (\Throwable $e) {
            $reason = 'error';
        }
        if ($reason !== null) {
            // @phpstan-ignore argument.type (ActionFlag::set() documents a string; Magento core passes true)
            $this->actionFlag->set('', ActionInterface::FLAG_NO_DISPATCH, true);
            $this->response->clearBody();
            $this->response->setHttpResponseCode(self::REFUSED);
            $this->response->setHeader(self::HEADER, $reason, true);
            $this->messages->refuse();
        }
    }

    /**
     * Whether the matched action has a page layout of its own. Only Magento's own layout update
     * (Merge) can say; any other one counts as no page layout.
     *
     * @param HttpRequest $request
     * @return bool
     */
    private function pageLayout(HttpRequest $request): bool
    {
        $update = $this->layout->getUpdate();
        return $update instanceof Merge
            && (bool) $update->pageHandleExists(strtolower((string) $request->getFullActionName()));
    }
}
