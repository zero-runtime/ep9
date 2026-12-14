// node v24.22.1 test/fixtures/url-setter-tests-additional.js (MIT; THIRD-PARTY-LICENSE, "Node.js"): the rows
// of the ported test-whatwg-url-custom-setters.js; the host of their URLs is example.com here.
module.exports = {
  'username': [
    {
      'comment': 'Surrogate pair',
      'href': 'https://example.com/',
      'new_value': '\uD83D\uDE00',
      'expected': {
        'href': 'https://%F0%9F%98%80@example.com/',
        'username': '%F0%9F%98%80'
      }
    },
    {
      'comment': 'Unpaired low surrogate 1',
      'href': 'https://example.com/',
      'new_value': '\uD83D',
      'expected': {
        'href': 'https://%EF%BF%BD@example.com/',
        'username': '%EF%BF%BD'
      }
    },
    {
      'comment': 'Unpaired low surrogate 2',
      'href': 'https://example.com/',
      'new_value': '\uD83Dnode',
      'expected': {
        'href': 'https://%EF%BF%BDnode@example.com/',
        'username': '%EF%BF%BDnode'
      }
    },
    {
      'comment': 'Unpaired high surrogate 1',
      'href': 'https://example.com/',
      'new_value': '\uDE00',
      'expected': {
        'href': 'https://%EF%BF%BD@example.com/',
        'username': '%EF%BF%BD'
      }
    },
    {
      'comment': 'Unpaired high surrogate 2',
      'href': 'https://example.com/',
      'new_value': '\uDE00node',
      'expected': {
        'href': 'https://%EF%BF%BDnode@example.com/',
        'username': '%EF%BF%BDnode'
      }
    }
  ],
  'password': [
    {
      'comment': 'Surrogate pair',
      'href': 'https://example.com/',
      'new_value': '\uD83D\uDE00',
      'expected': {
        'href': 'https://:%F0%9F%98%80@example.com/',
        'password': '%F0%9F%98%80'
      }
    },
    {
      'comment': 'Unpaired low surrogate 1',
      'href': 'https://example.com/',
      'new_value': '\uD83D',
      'expected': {
        'href': 'https://:%EF%BF%BD@example.com/',
        'password': '%EF%BF%BD'
      }
    },
    {
      'comment': 'Unpaired low surrogate 2',
      'href': 'https://example.com/',
      'new_value': '\uD83Dnode',
      'expected': {
        'href': 'https://:%EF%BF%BDnode@example.com/',
        'password': '%EF%BF%BDnode'
      }
    },
    {
      'comment': 'Unpaired high surrogate 1',
      'href': 'https://example.com/',
      'new_value': '\uDE00',
      'expected': {
        'href': 'https://:%EF%BF%BD@example.com/',
        'password': '%EF%BF%BD'
      }
    },
    {
      'comment': 'Unpaired high surrogate 2',
      'href': 'https://example.com/',
      'new_value': '\uDE00node',
      'expected': {
        'href': 'https://:%EF%BF%BDnode@example.com/',
        'password': '%EF%BF%BDnode'
      }
    }
  ],
  'pathname': [
    {
      'comment': 'Surrogate pair',
      'href': 'https://example.com/',
      'new_value': '/\uD83D\uDE00',
      'expected': {
        'href': 'https://example.com/%F0%9F%98%80',
        'pathname': '/%F0%9F%98%80'
      }
    },
    {
      'comment': 'Unpaired low surrogate 1',
      'href': 'https://example.com/',
      'new_value': '/\uD83D',
      'expected': {
        'href': 'https://example.com/%EF%BF%BD',
        'pathname': '/%EF%BF%BD'
      }
    },
    {
      'comment': 'Unpaired low surrogate 2',
      'href': 'https://example.com/',
      'new_value': '/\uD83Dnode',
      'expected': {
        'href': 'https://example.com/%EF%BF%BDnode',
        'pathname': '/%EF%BF%BDnode'
      }
    },
    {
      'comment': 'Unpaired high surrogate 1',
      'href': 'https://example.com/',
      'new_value': '/\uDE00',
      'expected': {
        'href': 'https://example.com/%EF%BF%BD',
        'pathname': '/%EF%BF%BD'
      }
    },
    {
      'comment': 'Unpaired high surrogate 2',
      'href': 'https://example.com/',
      'new_value': '/\uDE00node',
      'expected': {
        'href': 'https://example.com/%EF%BF%BDnode',
        'pathname': '/%EF%BF%BDnode'
      }
    }
  ],
  'search': [
    {
      'comment': 'Surrogate pair',
      'href': 'https://example.com/',
      'new_value': '\uD83D\uDE00',
      'expected': {
        'href': 'https://example.com/?%F0%9F%98%80',
        'search': '?%F0%9F%98%80'
      }
    },
    {
      'comment': 'Unpaired low surrogate 1',
      'href': 'https://example.com/',
      'new_value': '\uD83D',
      'expected': {
        'href': 'https://example.com/?%EF%BF%BD',
        'search': '?%EF%BF%BD'
      }
    },
    {
      'comment': 'Unpaired low surrogate 2',
      'href': 'https://example.com/',
      'new_value': '\uD83Dnode',
      'expected': {
        'href': 'https://example.com/?%EF%BF%BDnode',
        'search': '?%EF%BF%BDnode'
      }
    },
    {
      'comment': 'Unpaired high surrogate 1',
      'href': 'https://example.com/',
      'new_value': '\uDE00',
      'expected': {
        'href': 'https://example.com/?%EF%BF%BD',
        'search': '?%EF%BF%BD'
      }
    },
    {
      'comment': 'Unpaired high surrogate 2',
      'href': 'https://example.com/',
      'new_value': '\uDE00node',
      'expected': {
        'href': 'https://example.com/?%EF%BF%BDnode',
        'search': '?%EF%BF%BDnode'
      }
    }
  ],
  'hash': [
    {
      'comment': 'Surrogate pair',
      'href': 'https://example.com/',
      'new_value': '\uD83D\uDE00',
      'expected': {
        'href': 'https://example.com/#%F0%9F%98%80',
        'hash': '#%F0%9F%98%80'
      }
    },
    {
      'comment': 'Unpaired low surrogate 1',
      'href': 'https://example.com/',
      'new_value': '\uD83D',
      'expected': {
        'href': 'https://example.com/#%EF%BF%BD',
        'hash': '#%EF%BF%BD'
      }
    },
    {
      'comment': 'Unpaired low surrogate 2',
      'href': 'https://example.com/',
      'new_value': '\uD83Dnode',
      'expected': {
        'href': 'https://example.com/#%EF%BF%BDnode',
        'hash': '#%EF%BF%BDnode'
      }
    },
    {
      'comment': 'Unpaired high surrogate 1',
      'href': 'https://example.com/',
      'new_value': '\uDE00',
      'expected': {
        'href': 'https://example.com/#%EF%BF%BD',
        'hash': '#%EF%BF%BD'
      }
    },
    {
      'comment': 'Unpaired high surrogate 2',
      'href': 'https://example.com/',
      'new_value': '\uDE00node',
      'expected': {
        'href': 'https://example.com/#%EF%BF%BDnode',
        'hash': '#%EF%BF%BDnode'
      }
    }
  ]
};
