import test from "node:test";
import assert from "node:assert/strict";
import { clientDeskArtUrl, deskArtUrl, imageSrc } from "./api.js";
import {
  hasProductCutout,
  homepageDerivativeUrl,
  isProductCutoutUrl,
  preferFullImage,
  productCutoutUrl,
  rasterSiblings,
  withCatalogCache,
} from "./image-urls.js";
import PRODUCT_CUTOUTS from "./data/product-cutouts.json" with { type: "json" };

const sampleCtId = PRODUCT_CUTOUTS.ids?.[0] || PRODUCT_CUTOUTS.ranges?.[0]?.[0];
const samplePublicId = String(sampleCtId * 2);
const rev = PRODUCT_CUTOUTS.rev;

test("product cutout helpers preserve transparent WebP URLs without .jpg rewrite", () => {
  assert.equal(hasProductCutout(sampleCtId), true);
  assert.equal(hasProductCutout(999999999), false);

  const full = productCutoutUrl(sampleCtId, { thumb: false });
  const thumb = productCutoutUrl(sampleCtId, { thumb: true });
  assert.equal(full, `/card-images/product-cutouts/${sampleCtId}.webp?v=${rev}`);
  assert.equal(thumb, `/card-images/product-cutouts/${sampleCtId}_thumb.webp?v=${rev}`);
  assert.equal(isProductCutoutUrl(full), true);
  assert.equal(isProductCutoutUrl(thumb), true);

  assert.equal(preferFullImage(thumb), full);
  assert.equal(preferFullImage(`https://cdn.pokoin.com/product-cutouts/${sampleCtId}_thumb.webp?v=${rev}`), full);
  assert.equal(homepageDerivativeUrl(full), thumb);
  assert.equal(withCatalogCache(full), full);
  assert.deepEqual(rasterSiblings(full, { full: true }), [full]);
  assert.deepEqual(rasterSiblings(thumb, { full: false }), [thumb, full]);
});

test("imageSrc and deskArtUrl route listed Pokemon products to cutouts while leaving singles and other games untouched", () => {
  const product = {
    id: samplePublicId,
    name: "Destined Rivals Elite Trainer Box",
    itemKind: "product",
    productType: "booster_bundle",
    imageUrl: `/card-images/${samplePublicId}_destined-rivals-elite-trainer-box.jpg`,
    tileImageUrl: `/card-images/${samplePublicId}_destined-rivals-elite-trainer-box_homepage.webp`,
  };
  assert.equal(imageSrc(product, "hero"), `/card-images/product-cutouts/${sampleCtId}.webp?v=${rev}`);
  assert.equal(imageSrc(product, "grid"), `/card-images/product-cutouts/${sampleCtId}_thumb.webp?v=${rev}`);
  assert.equal(imageSrc(product, "suggest"), `/card-images/product-cutouts/${sampleCtId}_thumb.webp?v=${rev}`);
  assert.equal(clientDeskArtUrl(product), `https://cdn.pokoin.com/product-cutouts/${sampleCtId}.webp?v=${rev}`);
  assert.equal(
    deskArtUrl({ ...product, deskArtUrl: `https://cdn.pokoin.com/${sampleCtId}_destined-rivals-elite-trainer-box.jpg` }),
    `https://cdn.pokoin.com/product-cutouts/${sampleCtId}.webp?v=${rev}`,
  );

  // Satellite game with the same numeric id must never use Pokemon product cutouts
  const otherGame = {
    id: samplePublicId,
    name: "Other Game Box",
    imageUrl: `/card-images/one-piece/${samplePublicId}_box.jpg`,
  };
  assert.equal(isProductCutoutUrl(imageSrc(otherGame, "hero", "one_piece")), false);
  assert.equal(isProductCutoutUrl(imageSrc(otherGame, "grid")), false);
});
