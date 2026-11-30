import { faHardDrive, faTrash } from '@fortawesome/free-solid-svg-icons';
import { FontAwesomeIcon } from '@fortawesome/react-fontawesome';
import { Table } from '@mantine/core';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { httpErrorToHuman } from '@/api/axios.ts';
import Button from '@/elements/buttons/Button.tsx';
import Badge from '@/elements/data-display/Badge.tsx';
import TitleCard from '@/elements/data-display/TitleCard.tsx';
import Alert from '@/elements/feedback/Alert.tsx';
import Spinner from '@/elements/feedback/Spinner.tsx';
import Group from '@/elements/layout/Group.tsx';
import Stack from '@/elements/layout/Stack.tsx';
import ConfirmationModal from '@/elements/modals/ConfirmationModal.tsx';
import Tooltip from '@/elements/overlays/Tooltip.tsx';
import Text from '@/elements/typography/Text.tsx';
import { bytesToString } from '@/lib/format/size.ts';
import { formatTimestamp } from '@/lib/format/time.ts';
import { useToast } from '@/providers/ToastProvider.tsx';
import { type CachedBuild, clearCache, getCaches, type NodeCache, PACKAGE } from '../api.ts';
import { useExtTranslations } from '../translations.ts';

export const cacheKey = [PACKAGE, 'cache'] as const;

/** Per node: the Hytale builds in its cache, and a way to clear it. */
export default function BuildCacheCard({ canManage }: { canManage: boolean }) {
  const { t } = useExtTranslations();
  const { addToast } = useToast();
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: cacheKey,
    queryFn: getCaches,
    // a fill takes a minute or so: follow it
    refetchInterval: (current) =>
      current.state.data?.nodes.some((node) => node.builds.some((build) => build.state === 'filling')) ? 5000 : false,
  });
  const [clearing, setClearing] = useState<NodeCache | null>(null);

  return (
    <TitleCard title={t('cache.title', {})} icon={<FontAwesomeIcon icon={faHardDrive} />}>
      <Stack gap='md'>
        <Text size='sm' c='dimmed'>
          {t('cache.description', {})}
        </Text>
        {query.isLoading ? (
          <Group justify='center' py='md'>
            <Spinner />
          </Group>
        ) : query.error || !query.data ? (
          <Alert color='red'>{httpErrorToHuman(query.error)}</Alert>
        ) : (
          <>
            {query.data.enabled ? null : <Alert color='yellow'>{t('cache.off', {})}</Alert>}
            {query.data.nodes.length === 0 ? (
              <Text size='sm'>{t('cache.empty', {})}</Text>
            ) : (
              <Table.ScrollContainer minWidth={640}>
                <Table verticalSpacing='xs'>
                  <Table.Thead>
                    <Table.Tr>
                      <Table.Th>{t('cache.node', {})}</Table.Th>
                      <Table.Th>{t('cache.patchline', {})}</Table.Th>
                      <Table.Th>{t('cache.version', {})}</Table.Th>
                      <Table.Th>{t('cache.size', {})}</Table.Th>
                      <Table.Th>{t('cache.lastFill', {})}</Table.Th>
                      <Table.Th>{t('cache.status', {})}</Table.Th>
                      {canManage ? <Table.Th /> : null}
                    </Table.Tr>
                  </Table.Thead>
                  <Table.Tbody>
                    {query.data.nodes.map((node) => (
                      <NodeRows key={node.node_uuid} node={node} canManage={canManage} onClear={setClearing} />
                    ))}
                  </Table.Tbody>
                </Table>
              </Table.ScrollContainer>
            )}
          </>
        )}
      </Stack>
      <ConfirmationModal
        opened={clearing !== null}
        onClose={() => setClearing(null)}
        title={t('cache.clearTitle', { node: clearing?.node_name ?? '' })}
        confirm={t('cache.clear', {})}
        onConfirmed={async () => {
          if (!clearing) return;
          try {
            await clearCache(clearing.node_uuid);
            addToast(t('cache.cleared', {}), 'success');
          } catch (error) {
            addToast(httpErrorToHuman(error), 'error');
          }
          setClearing(null);
          await queryClient.invalidateQueries({ queryKey: cacheKey });
        }}
      >
        {t('cache.clearBody', {})}
      </ConfirmationModal>
    </TitleCard>
  );
}

function NodeRows({
  node,
  canManage,
  onClear,
}: {
  node: NodeCache;
  canManage: boolean;
  onClear: (node: NodeCache) => void;
}) {
  const { t } = useExtTranslations();
  const rows: (CachedBuild | null)[] = node.builds.length > 0 ? node.builds : [null];

  return (
    <>
      {rows.map((build, index) => (
        <Table.Tr key={build?.patchline ?? 'none'}>
          {index === 0 ? <Table.Td rowSpan={rows.length}>{node.node_name}</Table.Td> : null}
          {build ? <BuildCells build={build} /> : <Table.Td colSpan={5}>{t('cache.noBuilds', {})}</Table.Td>}
          {canManage && index === 0 ? (
            <Table.Td rowSpan={rows.length}>
              <Button
                size='xs'
                variant='light'
                color='red'
                leftSection={<FontAwesomeIcon icon={faTrash} />}
                onClick={() => onClear(node)}
              >
                {t('cache.clear', {})}
              </Button>
            </Table.Td>
          ) : null}
        </Table.Tr>
      ))}
    </>
  );
}

function BuildCells({ build }: { build: CachedBuild }) {
  const { t } = useExtTranslations();

  return (
    <>
      <Table.Td>{build.patchline}</Table.Td>
      <Table.Td>{build.version}</Table.Td>
      <Table.Td>{build.size === null ? '—' : bytesToString(build.size)}</Table.Td>
      <Table.Td>{build.filled ? formatTimestamp(build.filled) : '—'}</Table.Td>
      <Table.Td>
        {build.state === 'ready' ? (
          <Tooltip
            label={t('cache.checked', { time: formatTimestamp(build.verified ?? build.filled ?? build.started) })}
          >
            <Badge color='green' variant='light'>
              {t('cache.state.ready', {})}
            </Badge>
          </Tooltip>
        ) : build.state === 'filling' ? (
          <Badge color='blue' variant='light'>
            {t('cache.state.filling', {})}
          </Badge>
        ) : (
          <Tooltip label={build.error ?? ''} multiline w={320}>
            <Badge color='red' variant='light'>
              {t('cache.state.failed', {})}
            </Badge>
          </Tooltip>
        )}
      </Table.Td>
    </>
  );
}
