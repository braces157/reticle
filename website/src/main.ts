import { initFreeze } from './lib/freeze';
import { initLastSnip } from './lib/last-snip';
import { initScene } from './lib/scene';
import { initTry } from './lib/try';
import { initCopyButtons } from './lib/ui';

initScene(initTry());
initLastSnip();
initCopyButtons();
initFreeze().catch(console.error);
