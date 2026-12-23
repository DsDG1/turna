import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:turna/domain/update/remote_config.dart';

Map<String, Object?> _definition({
  String id = 'remote.sample',
  String type = 'bool',
  Object? defaultValue = true,
  String control = 'switch',
  String scope = 'user',
  String destination = 'appearanceAndSound',
  Map<String, Object?>? constraints,
  Map<String, Object?>? visibility,
  String title = '示例',
  String description = '说明',
  int order = 10,
}) =>
    <String, Object?>{
      'id': id,
      'schemaVersion': 1,
      'type': type,
      'default': defaultValue,
      'scope': scope,
      'control': control,
      'copy': {'title': title, 'description': description},
      'destination': destination,
      'order': order,
      if (constraints != null) 'constraints': constraints,
      if (visibility != null) 'visibility': visibility,
    };

String _doc(
  List<Object?> settings, {
  Map<String, Object?> flags = const {},
}) =>
    jsonEncode(<String, Object?>{
      'format': kRemoteConfigFormat,
      'settings': settings,
      'flags': flags,
    });

Map<String, Object?> _nestedVisibility(int groups) {
  Map<String, Object?> condition = <String, Object?>{
    'flag': 'remote.flag',
    'equals': true,
  };
  for (var i = 0; i < groups; i++) {
    condition = <String, Object?>{
      'all': <Object?>[condition],
    };
  }
  return condition;
}

void main() {
  test('parses settings, typed flags, constraints and destination order', () {
    final snapshot = parseRemoteConfigJson(
      _doc(
        [
          _definition(id: 'remote.b', order: 20),
          _definition(id: 'remote.a', order: 10),
          _definition(
            id: 'remote.choice',
            type: 'choice',
            defaultValue: 'normal',
            control: 'choice',
            destination: 'advanced',
            constraints: {
              'choices': ['normal', 'compact'],
            },
          ),
          _definition(
            id: 'remote.slider',
            type: 'double',
            defaultValue: 1.5,
            control: 'slider',
            destination: 'advanced',
            constraints: {
              'min': 0.0,
              'max': 4.0,
              'step': 0.5,
            },
          ),
        ],
        flags: {
          'remote.flag': true,
          'remote.count': 4,
          'remote.rate': 1.5,
          'remote.name': 'x',
        },
      ),
    );

    expect(snapshot.settings, hasLength(4));
    expect(snapshot.rejectedDefinitions, 0);
    expect(snapshot.flagBool('remote.flag'), isTrue);
    expect(snapshot.flagInt('remote.count'), 4);
    expect(snapshot.flagDouble('remote.rate'), 1.5);
    expect(snapshot.flagString('remote.name'), 'x');
    expect(
        snapshot
            .settingsForDestination('appearanceAndSound')
            .map((setting) => setting.id),
        ['remote.a', 'remote.b']);

    final choice = snapshot.definition('remote.choice')!;
    expect(choice.acceptsValue('compact'), isTrue);
    expect(choice.acceptsValue('other'), isFalse);
    final slider = snapshot.definition('remote.slider')!;
    expect(slider.acceptsValue(4), isTrue);
    expect(slider.acceptsValue(4.5), isFalse);
    expect(slider.normalizeValue(2), 2.0);
    expect(slider.normalizeValue(2), isA<double>());
  });

  test('evaluates all/any/not plus flag and setting conditions', () {
    final snapshot = parseRemoteConfigJson(
      _doc(
        [
          _definition(
            id: 'remote.visible',
            visibility: {
              'all': [
                {'flag': 'remote.flag', 'equals': true},
                {
                  'any': [
                    {
                      'not': {'setting': 'remote.other', 'equals': false}
                    },
                    {'setting': 'remote.other', 'equals': false},
                  ],
                },
              ],
            },
          ),
        ],
        flags: {'remote.flag': true},
      ),
    );

    final condition = snapshot.definition('remote.visible')!.visibility!;
    bool evaluate({required bool flag, required bool other}) =>
        condition.evaluate(
          flags: {'remote.flag': flag},
          valueFor: (id) => id == 'remote.other' ? other : null,
        );

    expect(evaluate(flag: true, other: true), isTrue);
    expect(evaluate(flag: true, other: false), isTrue);
    expect(evaluate(flag: false, other: true), isFalse);
  });

  test('visibility nesting and node budget are bounded', () {
    final allowed = parseRemoteConfigJson(
      _doc([
        _definition(id: 'remote.deep', visibility: _nestedVisibility(3)),
      ]),
    );
    expect(allowed.settings, hasLength(1));

    final tooDeep = parseRemoteConfigJson(
      _doc([
        _definition(id: 'remote.tooDeep', visibility: _nestedVisibility(4)),
      ]),
    );
    expect(tooDeep.settings, isEmpty);
    expect(tooDeep.rejectedDefinitions, 1);

    final wide = <Object?>[
      {
        'all': [
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
          {'flag': 'remote.flag'},
        ],
      },
      for (var i = 0; i < 15; i++)
        {
          'all': [
            {'flag': 'remote.flag'},
            {'flag': 'remote.flag'},
          ],
        },
    ];
    final tooWide = parseRemoteConfigJson(
      _doc([
        _definition(
          id: 'remote.tooWide',
          visibility: {'all': wide},
        ),
      ]),
    );
    expect(tooWide.settings, isEmpty);
    expect(tooWide.rejectedDefinitions, 1);
  });

  test('invalid definitions are rejected individually without dropping others',
      () {
    final snapshot = parseRemoteConfigJson(
      _doc([
        _definition(id: 'remote.ok'),
        _definition(id: 'remote.ok', title: '重复'),
        _definition(id: 'remote.badType', type: 'string'),
        _definition(
          id: 'remote.switchType',
          type: 'int',
          defaultValue: 1,
          control: 'switch',
        ),
        _definition(
          id: 'remote.choiceDuplicate',
          type: 'choice',
          defaultValue: 'a',
          control: 'choice',
          constraints: {
            'choices': ['a', 'a'],
          },
        ),
        _definition(
          id: 'remote.sliderRange',
          type: 'int',
          defaultValue: 1,
          control: 'slider',
          constraints: {'min': 0},
        ),
        _definition(
          id: 'remote.defaultOut',
          type: 'int',
          defaultValue: 999,
          control: 'stepper',
          constraints: {'min': 0, 'max': 10},
        ),
        _definition(id: 'remote.destination', destination: 'nowhere'),
        _definition(id: 'remote.emptyTitle', title: '   '),
        _definition(
          id: 'remote.badVisibility',
          visibility: {'bogus': true},
        ),
        _definition(id: 'remote.longTitle', title: 'x' * 121),
        _definition(
          id: 'remote.longDescription',
          description: 'x' * 501,
        ),
      ]),
    );

    expect(snapshot.settings.map((setting) => setting.id), ['remote.ok']);
    expect(snapshot.rejectedDefinitions, 11);
  });

  test('flags and choice option limits reject malformed documents', () {
    expect(
      () => parseRemoteConfigJson(
        jsonEncode({
          'format': kRemoteConfigFormat,
          'flags': {'bad key!': true},
        }),
      ),
      throwsA(isA<RemoteConfigException>()),
    );
    expect(
      () => parseRemoteConfigJson(
        jsonEncode({
          'format': kRemoteConfigFormat,
          'flags': {'remote.bad': <String, Object?>{}},
        }),
      ),
      throwsA(isA<RemoteConfigException>()),
    );
    expect(
      () => parseRemoteConfigJson(
        jsonEncode({
          'format': 'turna-config/2',
        }),
      ),
      throwsA(isA<RemoteConfigException>()),
    );

    final tooManyChoices = _definition(
      id: 'remote.manyChoices',
      type: 'choice',
      defaultValue: 'c0',
      control: 'choice',
      constraints: {
        'choices': [for (var i = 0; i < kMaxSettingChoices + 1; i++) 'c$i'],
      },
    );
    final snapshot = parseRemoteConfigJson(_doc([tooManyChoices]));
    expect(snapshot.settings, isEmpty);
    expect(snapshot.rejectedDefinitions, 1);

    final tooManySettings = [
      for (var i = 0; i < kMaxRemoteSettings + 1; i++)
        _definition(id: 'remote.s$i'),
    ];
    expect(
      () => parseRemoteConfigJson(_doc(tooManySettings)),
      throwsA(isA<RemoteConfigException>()),
    );
  });

  test('merge rejects duplicate ids and overlays flags', () {
    final first = parseRemoteConfigJson(
      _doc([
        _definition(id: 'remote.same', defaultValue: true),
      ], flags: {
        'remote.flag': false
      }),
    );
    final second = parseRemoteConfigJson(
      _doc([
        _definition(id: 'remote.same', defaultValue: false),
        _definition(id: 'remote.extra'),
      ], flags: {
        'remote.flag': true
      }),
    );
    final merged = first.merge(second);
    expect(merged.settings.map((setting) => setting.id),
        containsAll(['remote.same', 'remote.extra']));
    expect(merged.definition('remote.same')?.defaultValue, isTrue);
    expect(merged.rejectedDefinitions, 1);
    expect(merged.flagBool('remote.flag'), isTrue);
  });
}
