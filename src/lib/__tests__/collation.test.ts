import { describe, it, expect } from 'vitest';
import { collationArg, collationSummary, LOCALES, withCollation, type Collation } from '../collation';
import { buildRunnableCommand } from '../mongoCommand';
import { CODE_LANGUAGES, generateQueryCode, type CodeLanguage } from '../queryCodeGen';

const collation: Collation = { locale: 'en', strength: 2, numericOrdering: true };
const code = (lang: CodeLanguage, queryType: 'find' | 'aggregate', c?: Collation) =>
  generateQueryCode(lang, {
    db: 'shop',
    collection: 'users',
    query: queryType === 'find'
      ? { queryType, filter: { n: 'bob' }, collation: c }
      : { queryType, pipeline: [{ $match: { n: 'bob' } }], collation: c },
  });

describe('collation', () => {
  it('is sent only when one is chosen', () => {
    expect(collationArg(undefined)).toEqual({});
    expect(JSON.parse(collationArg(collation).collation!)).toEqual(collation);
  });

  it('is summed up by its locale, strength and the options that are on', () => {
    expect(collationSummary({ locale: 'fr' })).toBe('fr');
    expect(collationSummary(collation)).toBe('en · 2 · numericOrdering');
    expect(collationSummary({ locale: 'fr', caseFirst: 'upper', alternate: 'shifted', backwards: true }))
      .toBe('fr · caseFirst: upper · alternate: shifted · backwards');
  });

  it('drops an option set back to its default, and every option with the locale', () => {
    expect(withCollation(collation, { numericOrdering: undefined })).toEqual({ locale: 'en', strength: 2 });
    expect(withCollation(collation, { locale: undefined })).toBeUndefined();
  });

  it('keeps no options for the simple collation, which takes none', () => {
    expect(withCollation(collation, { locale: 'simple' })).toEqual({ locale: 'simple' });
  });

  it('lists each locale once, simple first', () => {
    expect(LOCALES[0]).toBe('simple');
    expect(new Set(LOCALES).size).toBe(LOCALES.length);
    expect(LOCALES).toEqual(expect.arrayContaining(['en', 'de@collation=phonebook', 'zh_Hant']));
  });
});

describe('collation in generated code', () => {
  it('mongosh', () => {
    const json = JSON.stringify(collation);
    expect(buildRunnableCommand({ queryType: 'find', filter: {}, sort: { n: 1 }, collation }, 'users'))
      .toBe(`db.users.find({}).collation(${json}).sort({"n":1})`);
    expect(code('mongosh', 'aggregate', collation)).toMatch(/\], \{ collation: \{"locale":"en".*\} \}\)$/s);
  });

  it.each([
    ['Node.js', ".collation({\"locale\":\"en\"", 'collection.aggregate(pipeline, { collation: {"locale":"en"'],
    ['Python', ".collation(Collation(**loads('", 'collection.aggregate(pipeline, collation=Collation(**loads('],
    ['Java', '.collation(Collation.builder()', '.collation(Collation.builder()'],
    ['C#', 'new FindOptions { Collation = Collation.FromBsonDocument(', 'new AggregateOptions { Collation = Collation.FromBsonDocument('],
    ['Go', 'options.Find().SetCollation(&options.Collation{', 'options.Aggregate().SetCollation(&options.Collation{'],
  ] as [CodeLanguage, string, string][])('%s', (lang, find, aggregate) => {
    expect(code(lang, 'find', collation)).toContain(find);
    expect(code(lang, 'aggregate', collation)).toContain(aggregate);
  });

  it('spells every option the way each typed driver does', () => {
    const all: Collation = {
      locale: 'fr', strength: 1, caseLevel: true, caseFirst: 'upper',
      numericOrdering: true, alternate: 'shifted', backwards: true,
    };
    const java = code('Java', 'find', all);
    for (const part of [
      '.locale("fr")', '.collationStrength(CollationStrength.PRIMARY)', '.caseLevel(true)',
      '.collationCaseFirst(CollationCaseFirst.UPPER)', '.numericOrdering(true)',
      '.collationAlternate(CollationAlternate.SHIFTED)', '.backwards(true)',
      'import com.mongodb.client.model.*;',
    ]) expect(java).toContain(part);
    expect(code('Go', 'find', all)).toContain(
      'Locale: "fr", Strength: 1, CaseLevel: true, CaseFirst: "upper", NumericOrdering: true, Alternate: "shifted", Backwards: true',
    );
  });

  it('is absent from every language when none is chosen', () => {
    for (const lang of CODE_LANGUAGES) {
      for (const type of ['find', 'aggregate'] as const) {
        expect(code(lang, type), lang).not.toMatch(/collation\W|Collation[ .{(]/);
      }
    }
  });
});
