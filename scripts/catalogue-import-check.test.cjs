'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { coverage, drift, gameExports } = require('./catalogue-import-check.cjs');

test('coverage skips pokoin_pokemon_expansions nationality lookup when satellite table lacks expansion_id', async () => {
  const queries = [];
  const pool = {
    async query(sql) {
      queries.push(sql);
      if (sql.includes('information_schema.columns')) {
        // Satellite DB: pokoin_pokemon_expansions exists only as a logo table without expansion_id.
        return { rows: [{ has_sales: false, has_expansions: false }] };
      }
      if (sql.includes('from set_rows')) {
        return {
          rows: [{
            expansion_id: 4916,
            set_name: 'Glorious Victors',
            first_imported: '2026-12-04 23:00:00+00',
            first_day: '2026-12-04',
            cards: 103,
            with_ct_id: 103,
          }],
        };
      }
      if (sql.includes('without_picture')) {
        return { rows: [{ expansion_id: 4916, without_picture: 0 }] };
      }
      throw new Error('Unexpected query: ' + sql);
    },
  };

  const rows = await coverage(pool, {
    schema: 'marketplace_yugioh',
    table: 'cardtrader_blueprints',
    today: new Date('2026-12-16T00:00:00Z'),
  });
  assert.equal(rows.length, 1);
  assert.equal(rows[0].set, 'Glorious Victors');
  assert.equal(rows[0].cards, 103);
  assert.equal(rows[0].withoutPicture, 0);
  assert.ok(!queries.some((q) => q.includes('from public.pokoin_pokemon_expansions')));
});

test('gameExports + drift reports zero false gone rows when all game expansions are passed', () => {
  const cacheEntries = [
    ['/blueprints/export{"expansion_id":4799}', [{ id: 101, name: 'Mega Rayquaza ex', fixed_properties: { collector_number: '144/144' } }]],
    ['/blueprints/export{"expansion_id":4679}', [{ id: 102, name: 'Pikachu', fixed_properties: { collector_number: '001/200' } }]],
    ['/blueprints/export{"expansion_id":9999}', [{ id: 999, name: 'Other Game Card' }]],
  ];
  const rawRows = [
    { id: 101, expansion_id: 4799, name: 'Mega Rayquaza ex', collector_number: '144/144' },
    { id: 102, expansion_id: 4679, name: 'Pikachu', collector_number: '001/200' },
  ];
  const exported = gameExports(cacheEntries, [4799, 4679]);
  const res = drift(exported, rawRows, { '4799': 'Delta Reign', '4679': '30th Celebration' });
  assert.equal(res.missing.count, 0);
  assert.equal(res.gone.count, 0);
  assert.equal(res.name.count, 0);
  assert.equal(res.number.count, 0);
});
