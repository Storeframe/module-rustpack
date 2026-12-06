<?php
declare(strict_types=1);

namespace Storeframe\Rustpack\Console\Command;

use Storeframe\Rustpack\Model\Build\BundleBuilder;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;

/**
 * `bin/magento rustpack:build`: starts the build the static content deploy starts
 * (Model/Build/BundleBuilder.php), for a deploy whose static content another tool than Magento
 * deployed. Run it after the static content is in place and before the release goes live.
 * A theme and language that already has this deploy's bundles is left alone, so running it after
 * Magento's own static content deploy costs one start of Magento and builds nothing. Exits with
 * success, and so never fails a deploy: a failed build leaves pages loading the normal way. With
 * `--strict` it exits with failure when the build reported an error, for a deploy that wants to stop.
 * What the build says goes to the log and to this command's output (`-q` silences the output).
 */
class Build extends Command
{
    private const JOBS = 'jobs';
    private const STRICT = 'strict';

    /**
     * Constructor.
     *
     * @param BundleBuilder $bundleBuilder
     */
    public function __construct(private readonly BundleBuilder $bundleBuilder)
    {
        parent::__construct();
    }

    /**
     * @inheritdoc
     */
    protected function configure(): void
    {
        $this->setName('rustpack:build')
            ->setDescription('Build the rustpack bundles of the deployed static content that has none yet')
            ->addOption(self::JOBS, 'j', InputOption::VALUE_REQUIRED, 'Threads per theme, 1 to 4', '2')
            ->addOption(self::STRICT, null, InputOption::VALUE_NONE, 'Exit with 1 when the build reported an error');
        parent::configure();
    }

    /**
     * @inheritdoc
     */
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $ok = $this->bundleBuilder->build([self::JOBS => (int) $input->getOption(self::JOBS)], true, $output);
        return $ok || !$input->getOption(self::STRICT) ? Command::SUCCESS : Command::FAILURE;
    }
}
