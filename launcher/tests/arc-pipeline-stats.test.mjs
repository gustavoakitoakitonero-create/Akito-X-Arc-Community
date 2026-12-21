import test from 'node:test'
import assert from 'node:assert/strict'
import { pipelineStats } from '../src/pipelineStats.ts'

test('preload reports use created and recovered totals, never the queue peak', () => {
  assert.deepEqual(pipelineStats('every queued one is made made=3473 loaded_from_blob=204 made_without_blob=3269 pipeline_queue_peak=3224'), {loaded:204,compiled:3269,failed:undefined})
})
test('writer reports include zero or positive errors and distinguish missing fields', () => {
  assert.deepEqual(pipelineStats('pipeline blobs since the start: loaded_with_blob=204 made_without=3269 written=3227 write_failed=0'), {loaded:204,compiled:3269,failed:0})
  assert.deepEqual(pipelineStats('pipeline blobs since the start: write_failed=5'), {loaded:undefined,compiled:undefined,failed:5})
  assert.equal(pipelineStats('pipelines being made=0'), null)
  assert.equal(pipelineStats('every queued one is made loaded_from_blob=invalid'), null)
})
