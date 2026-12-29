-- Unify Terastal Festival / Prismatic Evolutions / CSV9.5 Gold Hyper Rare Terapagos ex
-- into v633658, unify Terapagos & Friends Jumbo EN + TC into v613586, fix 633658 art_layout
-- (window -> bleed), and populate printed artists on 798420, 613586, and 613588.
BEGIN;
SET LOCAL lock_timeout = '5s';

DO $$ BEGIN
  IF pg_is_in_recovery() THEN RAISE EXCEPTION 'refusing to run on a replica'; END IF;
END $$;

UPDATE public.marketplace_search_candidates
SET version = 'v633658'
WHERE card_id IN (626326, 798420);

UPDATE public.marketplace_search_candidates
SET version = 'v613586'
WHERE card_id = 613588;

INSERT INTO public.marketplace_leftover_art_layouts (ct_id, layout, source, version, sampled_at)
VALUES (316829, 'bleed', 'manual_gold_hyper_rare', 'v633658', now())
ON CONFLICT (ct_id) DO UPDATE
  SET layout = 'bleed', source = 'manual_gold_hyper_rare', version = 'v633658', sampled_at = now();

UPDATE public.marketplace_leftover_art_layouts
SET version = 'v633658'
WHERE ct_id IN (313163, 399210);

UPDATE public.marketplace_leftover_art_layouts
SET version = 'v613586'
WHERE ct_id IN (306793, 306794);

UPDATE public.marketplace_search_candidates
SET art_layout = 'bleed'
WHERE card_id = 633658;

INSERT INTO public.marketplace_blueprint_artists
  (blueprint_id, ct_id, artist, illustrator, normalized_artist, source, confidence, match_reason, matched_at)
VALUES
  (399210, 399210, '5ban Graphics', '5ban Graphics', '5ban graphics', 'manual_card_inspection', 1.0, 'printed on CSV9.5 259/208 + same artwork as v633658', now()),
  (306793, 306793, 'Yamazaki Rei', 'Yamazaki Rei', 'yamazaki rei', 'manual_card_inspection', 1.0, 'printed on SVP 189 Terapagos & Friends', now()),
  (306794, 306794, 'Yamazaki Rei', 'Yamazaki Rei', 'yamazaki rei', 'manual_card_inspection', 1.0, 'printed on SV-P Terapagos & Friends TC', now())
ON CONFLICT (blueprint_id) DO UPDATE
  SET artist = EXCLUDED.artist,
      illustrator = EXCLUDED.illustrator,
      normalized_artist = EXCLUDED.normalized_artist,
      source = EXCLUDED.source,
      confidence = EXCLUDED.confidence,
      match_reason = EXCLUDED.match_reason,
      matched_at = now(),
      updated_at = now();

UPDATE public.pokoin_version_sets s
SET member_count = (SELECT count(*) FROM public.marketplace_search_candidates c WHERE c.version = s.version),
    art_layout = CASE WHEN s.version = 'v633658' THEN 'bleed' ELSE s.art_layout END,
    art_layout_source = CASE WHEN s.version = 'v633658' THEN 'manual_gold_hyper_rare' ELSE s.art_layout_source END,
    updated_at = now()
WHERE s.version IN ('v590040', 'v633658', 'v798420', 'v613586', 'v613588');

DELETE FROM public.pokoin_version_sets s
WHERE s.version IN ('v798420', 'v613588')
  AND NOT EXISTS (SELECT 1 FROM public.marketplace_search_candidates c WHERE c.version = s.version);

SELECT public.marketplace_refresh_artwork_cluster_sort(ARRAY['v590040', 'v633658', 'v613586']);

DELETE FROM public.marketplace_page_snapshots
WHERE (kind = 'version' AND key IN ('v590040', 'v633658', 'v798420', 'v613586', 'v613588'))
   OR (kind = 'species' AND key = '1024')
   OR (kind = 'artist' AND key IN ('5ban-graphics', 'yamazaki-rei'));

COMMIT;
