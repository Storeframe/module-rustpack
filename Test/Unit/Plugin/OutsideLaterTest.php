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
     * @param File|null $file the file driver; the real one when null
     * @return OutsideLater
     */
    private function plugin(bool $on, string $viewDir, ?File $file = null): OutsideLater
    {
        $config = $this->createStub(ScopeConfigInterface::class);
        $config->method('isSetFlag')->willReturnCallback(
            static fn (string $path): bool => $path === OutsideLater::XML_OUTSIDE_LATER && $on
        );
        $reader = $this->createStub(Reader::class);
        $reader->method('getModuleDir')->willReturn($viewDir);
        $renderer = $this->createStub(SecureHtmlRenderer::class);
        $renderer->method('renderTag')->willReturnCallback(
            static fn (string $tag, array $attrs, ?string $content): string => '<script>' . $content . '</script>'
        );
        return new OutsideLater(
            $config,
            $reader,
            $file ?? new File(),
            $renderer,
            $this->createStub(LoggerInterface::class)
        );
    }

    public function testOnPrintsTheScriptFirst(): void
    {
        $result = $this->plugin(true, dirname(__DIR__, 3) . '/view')
            ->afterRenderHeadContent($this->createStub(Renderer::class), '<title>t</title>');
        self::assertStringStartsWith('<script>(function (window, document) {', $result);
        self::assertStringNotContainsString('Plugin/OutsideLater.php', $result, 'the file comment is not printed');
        self::assertStringContainsString('data-requiremodule', $result);
        self::assertStringEndsWith("})(window, document);</script>\n<title>t</title>", $result);
    }

    public function testOnlyTheLeadingCommentIsLeftOut(): void
    {
        $file = $this->createStub(File::class);
        $file->method('fileGetContents')
            ->willReturn("\n/**\n * about\n */\nvar a = 1; /* kept */ var b = '/* text */';\n");
        $result = $this->plugin(true, '/view', $file)
            ->afterRenderHeadContent($this->createStub(Renderer::class), '');
        self::assertSame("<script>var a = 1; /* kept */ var b = '/* text */';</script>\n", $result);
    }

    public function testTheFileIsReadOncePerProcess(): void
    {
        $file = $this->createMock(File::class);
        $file->expects(self::once())->method('fileGetContents')->willReturn('/* c */var a = 1;');
        $plugin = $this->plugin(true, '/view', $file);
        foreach ([1, 2, 3] as $render) {
            self::assertSame(
                "<script>var a = 1;</script>\n<title>t</title>",
                $plugin->afterRenderHeadContent($this->createStub(Renderer::class), '<title>t</title>'),
                'render ' . $render
            );
        }
    }

    public function testAnUnreadableFileIsNotTriedAgain(): void
    {
        $file = $this->createMock(File::class);
        $file->expects(self::once())->method('fileGetContents')->willThrowException(new \RuntimeException('gone'));
        $plugin = $this->plugin(true, '/view', $file);
        foreach ([1, 2] as $render) {
            self::assertSame(
                '<title>t</title>',
                $plugin->afterRenderHeadContent($this->createStub(Renderer::class), '<title>t</title>'),
                'render ' . $render
            );
        }
    }

    public function testOffChangesNothing(): void
    {
        $result = $this->plugin(false, dirname(__DIR__, 3) . '/view')
            ->afterRenderHeadContent($this->createStub(Renderer::class), '<title>t</title>');
        self::assertSame('<title>t</title>', $result);
    }

    public function testMissingFileChangesNothing(): void
    {
        $result = $this->plugin(true, '/nonexistent')
            ->afterRenderHeadContent($this->createStub(Renderer::class), '<title>t</title>');
        self::assertSame('<title>t</title>', $result);
    }
}
