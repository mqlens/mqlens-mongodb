import 'i18next';

declare module 'i18next' {
  interface CustomTypeOptions {
    // On by default since i18next 27, this rejects an options argument that may
    // be `undefined`. Our helpers take `t` as `(key, options?) => string`, and
    // no catalog is declared here, so the check has no variables to look for.
    strictInterpolationChecks: false;
  }
}
