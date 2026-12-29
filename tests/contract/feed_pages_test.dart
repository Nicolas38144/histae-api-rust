// The release workflow copies this test into the pinned Flutter checkout.
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:histae_app/features/discovery/application/discovery_controller.dart';
import 'package:histae_app/features/discovery/data/discovery_models.dart';
import 'package:histae_app/features/discovery/data/discovery_repository.dart';
import 'package:http/http.dart' as http;

import 'support/auth_fixture.dart';
import 'support/discovery_fixture.dart';

void main() {
  test('two empty API pages lead to exactly one selectable profile', () async {
    final port = int.parse(Platform.environment['HISTAE_TEST_FEED_PORT']!);
    final token = Platform.environment['HISTAE_TEST_FEED_TOKEN']!;
    final expected = Platform.environment['HISTAE_TEST_FEED_EXPECTED']!;
    final cursors = <String?>[];
    String? next;
    final session = testSession((request) async {
      if (request.url.path != '/api/feed') {
        return defaultDiscoveryResponse(request);
      }
      expect(request.url.queryParameters['limit'], '20');
      final cursor = request.url.queryParameters['cursor'];
      expect(cursor, next);
      cursors.add(cursor);
      final response = await http.get(
        Uri.http('127.0.0.1:$port', '/api/feed', request.url.queryParameters),
        headers: {'Authorization': 'Bearer $token'},
      );
      expect(response.statusCode, 200);
      final page = jsonDecode(response.body);
      next = page['next_cursor'] as String?;
      if (cursors.length < 3) {
        expect(page['profiles'], isEmpty);
        expect(next, isNotNull);
      } else {
        expect(page['profiles'].single['user_id'], expected);
        expect(next, isNull);
      }
      return response;
    });
    addTearDown(session.dispose);
    await session.establish(testTokens);
    final controller = DiscoveryController(
      DiscoveryRepository(session),
      TestLocationSource(),
    );
    addTearDown(controller.dispose);

    await controller.activate();
    expect(controller.failure, isNull);
    expect(cursors, hasLength(3));
    expect(cursors.toSet(), hasLength(3));
    expect(controller.current?.id, expected);
    expect(controller.exhausted, isTrue);
    await controller.decide(SwipeDecision.pass);
    expect(controller.completedProfiles, 1);
    expect(controller.current, isNull);
    expect(cursors, hasLength(3));
  });
}
