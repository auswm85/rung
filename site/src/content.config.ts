import { defineCollection, z } from "astro:content";
import { docsLoader } from "@astrojs/starlight/loaders";
import { docsSchema } from "@astrojs/starlight/schema";

export const collections = {
  docs: defineCollection({
    loader: docsLoader(),
    schema: docsSchema({
      extend: z.object({
        // Version when this feature was introduced, e.g. "1.1.0".
        // Before that version is tagged, the badge reads "coming in v1.1.0".
        // "unreleased" is still accepted when the version is not known yet.
        since: z.string().optional(),
      }),
    }),
  }),
};
