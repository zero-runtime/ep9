// The ES module facade of node:events has the new named exports (map M4 W6 piece P2 EVT).
import { on, once, setMaxListeners, getMaxListeners, addAbortListener, getEventListeners } from 'node:events';
import events from 'events';
print(on === events.on, once === events.once, setMaxListeners === events.setMaxListeners);
print(getMaxListeners === events.getMaxListeners, addAbortListener === events.addAbortListener, getEventListeners === events.getEventListeners);
const t = new EventTarget();
setMaxListeners(4, t);
print(getMaxListeners(t));
