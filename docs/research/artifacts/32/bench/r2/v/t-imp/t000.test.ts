import { it, expect } from 'vitest'
import * as lib from '../src/index'
import { z } from 'zod'
import { addDays, format } from 'date-fns'
import semver from 'semver'
import YAML from 'yaml'
it('imp 0', () => { expect(typeof lib.f0 + typeof z.object + typeof addDays + typeof format + typeof semver.inc + typeof YAML.parse).toBe('function'.repeat(6)) })
