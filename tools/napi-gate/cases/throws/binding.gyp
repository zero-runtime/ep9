{
  'targets': [{
    'target_name': 'throws',
    'sources': ['throws.cc'],
    'cflags_cc!': ['-fno-exceptions'],
    'cflags_cc': ['-fexceptions'],
    'xcode_settings': { 'GCC_ENABLE_CPP_EXCEPTIONS': 'YES' },
    'msvs_settings': { 'VCCLCompilerTool': { 'ExceptionHandling': 1 } },
  }],
}
