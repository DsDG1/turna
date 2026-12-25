import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/service/remote_backup/remote_backup_busy_gate.dart';
import 'package:turna/views/settings/components/settings_app_updates_tile.dart';

import '../../helpers/update_fixtures.dart';

class _PreviewController extends UpdateController {
  _PreviewController({
    required super.engine,
    required super.store,
    required super.configStore,
    required super.activityGate,
  });

  int previewCalls = 0;

  @override
  bool get hasStaged => true;

  @override
  Future<StagedUpdatePreview?> previewStaged() async {
    previewCalls++;
    return const StagedUpdatePreview(
      configSettingCount: 2,
      featureBundles: {},
      featureTargets: [],
    );
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory sandbox;
  late _PreviewController controller;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('updates-preview-ui-');
    final prefs = await createUpdateTestPrefs(port: 1);
    final configStore = createUpdateConfigStore(prefs);
    final store = createUpdateStore(sandbox);
    final engine = createUpdateEngine(
      store: store,
      configStore: configStore,
    );
    controller = _PreviewController(
      engine: engine,
      store: store,
      configStore: configStore,
      activityGate: StudyActivityGate(),
    );
    await controller.init();
  });

  tearDown(() async {
    controller.dispose();
    if (await sandbox.exists()) await sandbox.delete(recursive: true);
  });

  testWidgets('updates sheet exposes Preview and wires it to the controller',
      (tester) async {
    await tester.pumpWidget(
      ChangeNotifierProvider<UpdateController>.value(
        value: controller,
        child: const MaterialApp(
          home: Scaffold(body: AppUpdatesSheetBody()),
        ),
      ),
    );
    await tester.pump();

    expect(find.byKey(const Key('app-updates-preview')), findsOneWidget);
    expect(find.text('预览'), findsOneWidget);

    await tester.tap(find.byKey(const Key('app-updates-preview')));
    await tester.pumpAndSettle();
    expect(controller.previewCalls, 1);
  });
}
