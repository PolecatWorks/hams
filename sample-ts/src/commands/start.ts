import type { Arguments, CommandBuilder } from 'yargs';
import { Hams, KickProbe, ManualProbe, hamsVersion, initLogger } from '../hams';

type Options = {};

export const command: string = 'start';
export const desc: string = 'Start hams based service';

export const builder: CommandBuilder<Options, Options> = (yargs) => yargs;

export const handler = async (_argv: Arguments<Options>): Promise<void> => {
    initLogger();
    console.log(`libhams version: ${hamsVersion()}`);

    const hams = new Hams('sample-ts', '0.1.0', '127.0.0.1:0', true);
    const manual = new ManualProbe('ts_manual', false);
    const kick = new KickProbe('ts_kick', 5000);

    try {
        manual.enable();
        hams.insertAlive(manual.boxed());
        hams.insertReady(manual.boxed());
        hams.insertStartup(manual.boxed());
        hams.insertAlive(kick.boxed());

        await hams.start();
        console.log(`HaMS listening on port: ${hams.boundPort()}`);
        console.log(`manual probe state: ${manual.check()}`);
        kick.kick();
    } finally {
        await hams.stop();
        kick.free();
        manual.free();
        await hams.free();
    }

    console.log('DONE');
    process.exit(0);
};
