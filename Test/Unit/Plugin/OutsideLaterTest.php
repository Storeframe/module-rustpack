<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Test\Unit\Plugin;

use Magento\Framework\App\Config\ScopeConfigInterface;
use Magento\Framework\Filesystem\Driver\File;
use Magento\Framework\Module\Dir\Reader;
use Magento\Framework\View\Helper\SecureHtmlRenderer;
use Magento\Framework\View\Page\Config\Renderer;
use PHPUnit\Framework\TestCase;
use Psr\Log\LoggerInterface;
use Storeframe\Rustpack\Plugin\OutsideLater;

/**
 * Plugin/OutsideLater.php: with the setting on, the module's script is printed inline in front of
 * the head content; off, or on any failure, the head content is returned as it came.
 */
class OutsideLaterTest extends TestCase
{
    /**
     * The plugin with the setting on or off and a module view folder.
     *
     * @param bool $on
     * @param string $viewDir
     * @return OutsideLater
     */
    private function plugin(bool $on, string $viewDir): OutsideLater
    {
        $config = $this->createMock(ScopeConfigInterface::class);
        $config->method('isSetFlag')->with(OutsideLater::XML_OUTSIDE_LATER)->willReturn($on);
        $reader = $this->createMock(Reader::class);
        $reader->method('getModuleDir')->willReturn($viewDir);
        $renderer = $this->createMock(SecureHtmlRenderer::class);
        $renderer->method('renderTag')->willReturnCallback(
            static fn (string $tag, array $attrs, ?string $content): string => '<script>' . $content . '</script>'
        );
        return new OutsideLater($config, $reader, new File(), $renderer, $this->createMock(LoggerInterface::class));
    }

    public function testOnPrintsTheScriptFirst(): void
    {
        $result = $this->plugin(true, dirname(__DIR__, 3) . '/view')
            ->afterRenderHeadContent($this->createMock(Renderer::class), '<title>t</title>');
        self::assertStringStartsWith('<script>/**', $result);
        self::assertStringContainsString('data-requiremodule', $result);
        self::assertStringEndsWith("</script>\n<title>t</title>", $result);
    }

    public function testOffChangesNothing(): void
    {
        $result = $this->plugin(false, dirname(__DIR__, 3) . '/view')
            ->afterRenderHeadContent($this->createMock(Renderer::class), '<title>t</title>');
        self::assertSame('<title>t</title>', $result);
    }

    public function testMissingFileChangesNothing(): void
    {
        $result = $this->plugin(true, '/nonexistent')
            ->afterRenderHeadContent($this->createMock(Renderer::class), '<title>t</title>');
        self::assertSame('<title>t</title>', $result);
    }
}
