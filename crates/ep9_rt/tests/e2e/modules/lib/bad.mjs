Promise.resolve().then(() => print('job of bad'));
setTimeout(() => print('timer of bad'), 1);
throw new Error('bad module');
