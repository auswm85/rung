/// <reference types="astro/client" />

/** Latest released version without the leading `v`, or null if unknown. */
declare const __LATEST_RELEASE__: string | null;

declare module "virtual:starlight/user-images" {
  type ImageMetadata = import("astro").ImageMetadata;
  export const logos: {
    dark?: ImageMetadata;
    light?: ImageMetadata;
  };
}

declare module "virtual:starlight/user-config" {
  const config: import("@astrojs/starlight/types").StarlightConfig;
  export default config;
}
