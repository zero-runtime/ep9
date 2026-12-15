print('dep before');
export const v = await new Promise((r) => setTimeout(() => r('dep value'), 3));
print('dep after');
