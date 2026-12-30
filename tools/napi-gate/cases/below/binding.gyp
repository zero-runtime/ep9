{
  'targets': [
    { 'target_name': 'outer', 'sources': ['outer.c'] },
    { 'target_name': 'inner1', 'sources': ['inner.c'] },
    { 'target_name': 'inner2', 'sources': ['inner.c'] },
    { 'target_name': 'zero', 'sources': ['version.c'], 'defines': ['OURS=0'] },
    { 'target_name': 'minus', 'sources': ['version.c'], 'defines': ['OURS=-5'] },
  ],
}
