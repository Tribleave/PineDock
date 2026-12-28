<script setup lang="ts">
import { t, locale } from './i18n';
import { onBeforeUnmount, ref, computed } from 'vue';
import {
  Bell,
  BellRing,
  CloudCheck,
  ExternalLink,
  Moon,
  Palette,
  RefreshCw,
  Settings2,
  ShieldAlert,
  Sun,
} from '@lucide/vue';
import LanguageSwitch from './LanguageSwitch.vue';
import { command, stamp, bytes, type State, type Notifications, type ReleaseInfo } from './drive';
const props = defineProps<{
  notifications: Notifications;
  update: ReleaseInfo;
  busy: string;
  stats: State['stats'];
  activeChannels?: number;
  policy: State['channelPolicy'];
}>();
const emit = defineEmits<{
  close: [];
  general: [];
  save: [prefs: Notifications];
  check: [action: 'notification_test' | 'open_releases' | 'check_update'];
  refreshed: [update: ReleaseInfo];
}>();
const night = defineModel<boolean>('night', { required: true });
const limit = defineModel<number>('limit', { required: true });
const channels = defineModel<number>('channels', { required: true });
const alerts = ref(false);
const draft = ref({ ...props.notifications });
const rows = computed(
  () =>
    [
      {
        key: 'alerts',
        icon: ShieldAlert,
        title: t('同步需要处理'),
        note: t('自动任务暂停或出现新的待核对项时提醒。'),
      },
      {
        key: 'summary',
        icon: CloudCheck,
        title: t('传输摘要'),
        note: t('合并近期上传、下载和移动，只显示数量。'),
      },
      {
        key: 'updates',
        icon: RefreshCw,
        title: t('新版本提醒'),
        note: t('每天检查一次 GitHub 正式版，不自动下载。'),
      },
    ] as const,
);
let generation = 0;
let timer: number | undefined;
function cancel() {
  ++generation;
  window.clearTimeout(timer);
}
onBeforeUnmount(cancel);
async function refresh() {
  const id = ++generation;
  try {
    // Read the daemon's last result. Only the explicit check button or a
    // saved opt-in may initiate an online request.
    const result = await command<ReleaseInfo>('update_status');
    if (id !== generation || props.busy) return;
    emit('refreshed', result);
    if (result.checking) timer = window.setTimeout(refresh, 1200);
  } catch {
    // A manual check surfaces any connection error through the main dialog.
  }
}
function select(show: boolean) {
  cancel();
  alerts.value = show;
  if (show) void refresh();
}
function checkNow() {
  cancel();
  emit('check', 'check_update');
}
</script>

<template>
  <div class="preferences">
    <h2 id="modal-title">{{ t('偏好设置') }}</h2>
    <div class="setting-tabs">
      <button :aria-pressed="!alerts" @click="select(false)"><Settings2 />{{ t('常规') }}</button>
      <button :aria-pressed="alerts" @click="select(true)"><Bell />{{ t('通知与更新') }}</button>
    </div>
    <form v-show="!alerts" @submit.prevent="emit('general')">
      <label
        >{{ t('缓存上限（GiB）')
        }}<input
          v-model.number="limit"
          type="number"
          step="any"
          :min="1 / 1024 ** 3"
          max="1048576"
          required
      /></label>
      <p>
        {{ t('所有空间') }} {{ bytes(stats.total ?? stats.used) }} {{ t('· 当前空间') }}
        {{ bytes(stats.used) }} {{ t('· 已固定') }}
        {{ bytes(stats.pinned) }}
      </p>
      <div class="channel-title">
        <label for="channel-count">{{ t('常规连接数') }} · {{ policy.min }}–{{ policy.max }}</label>
        <button
          type="button"
          class="reset-pool"
          @click="channels = policy.default"
          :disabled="channels === policy.default"
        >
          {{ t('恢复默认值 {0}', policy.default) }}
        </button>
      </div>
      <input
        id="channel-count"
        type="number"
        step="1"
        :min="policy.min"
        :max="policy.max"
        required
        v-model.number="channels"
        aria-describedby="pool-help"
      />
      <p id="pool-help" aria-live="polite">
        <template v-if="Number.isInteger(channels) && channels >= policy.min && channels <= policy.max">
          {{
            t(
              '所有空间共享，最多同时传输 {0} 个文件，为目录请求预留 {1} 个连接。',
              channels - policy.reserved,
              policy.reserved,
            )
          }}
          <span class="pool-status" v-if="activeChannels && activeChannels !== channels">{{
            t('当前上限为 {0}，新设置将在下次连接时生效。', activeChannels)
          }}</span>
        </template>
        <span v-else class="pool-status">{{ t('常规连接数应在 3 到 16 之间。') }}</span>
      </p>
      <div class="pref">
        {{ t('语言') }}
        <div class="spacer"></div>
        <LanguageSwitch />
      </div>
      <div class="pref">
        <Palette />{{ t('界面外观') }}
        <div class="spacer"></div>
        <button type="button" class="btn" @click="night = !night">
          <component :is="night ? Moon : Sun" />{{ night ? t('深色') : t('浅色') }}
        </button>
      </div>
      <p>PineDock {{ update.current }} · Linux</p>
      <div class="actions">
        <button type="button" class="btn" @click="emit('close')">{{ t('关闭') }}</button>
        <button class="btn primary">{{ t('保存设置') }}</button>
      </div>
    </form>
    <form v-if="alerts" @submit.prevent="emit('save', draft)">
      <button
        v-for="row in rows"
        :key="row.key"
        class="notice-option"
        type="button"
        role="switch"
        :aria-checked="draft[row.key]"
        :aria-label="row.title"
        @click="draft[row.key] = !draft[row.key]"
      >
        <component :is="row.icon" />
        <span
          ><b>{{ row.title }}</b
          ><small>{{ row.note }}</small></span
        >
        <i aria-hidden="true"></i>
      </button>
      <div class="release-info">
        <div>
          <b>PineDock {{ update.current }}</b>
          <small role="status" :class="{ warn: update.failed, newer: update.available }">
            {{ update.message }}
          </small>
          <small v-if="update.checked">{{ t('上次成功检查') }} {{ stamp(update.checked, true) }}</small>
        </div>
        <button type="button" class="btn" :disabled="update.checking" @click="checkNow">
          {{ t('检查更新') }}
        </button>
      </div>
      <div class="notice-tools">
        <button type="button" @click="emit('check', 'notification_test')">
          <BellRing />{{ t('发送测试通知') }}
        </button>
        <button type="button" @click="emit('check', 'open_releases')">
          {{ t('GitHub 发布页') }}<ExternalLink />
        </button>
      </div>
      <div class="actions">
        <button type="button" class="btn" @click="emit('close')">{{ t('取消') }}</button>
        <button class="btn primary">{{ t('保存设置') }}</button>
      </div>
    </form>
  </div>
</template>

<style scoped>
.channel-title {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.channel-title label {
  margin: 0;
}
.reset-pool {
  color: var(--accent);
  font-size: 12px;
  padding: 3px 0;
}
.reset-pool:disabled {
  color: var(--secondary);
  opacity: 0.75;
}
.pool-status {
  display: block;
  color: var(--accent);
}

.setting-tabs,
.notice-tools,
.release-info,
.notice-option {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.setting-tabs {
  margin: 18px 0 10px;
  gap: 4px;
  padding: 4px;
  border-radius: 12px;
  background: var(--tint);
}
.setting-tabs button {
  flex: 1;
  height: 34px;
  justify-content: center;
  color: var(--secondary);
  font-weight: 550;
}
.setting-tabs button[aria-pressed='true'] {
  background: var(--base);
  box-shadow: 0 2px 6px #17264814;
  color: var(--accent);
}
.notice-option {
  width: 100%;
  text-align: left;
  white-space: normal;
  padding: 13px 2px;
  gap: 13px;
  border-bottom: 1px solid var(--line);
  border-radius: 0;
}
.notice-option:nth-child(3) {
  border: 0;
}
.notice-option svg {
  color: var(--accent);
  width: 20px;
  height: 20px;
}
.notice-option span {
  flex: 1;
}
.preferences b {
  font-size: 14px;
  font-weight: 600;
}
.preferences small {
  display: block;
  margin-top: 3px;
  font-size: 12px;
  color: var(--secondary);
  line-height: 1.5;
}
.notice-option i {
  width: 35px;
  height: 21px;
  border-radius: 16px;
  background: var(--dim);
  padding: 3px;
  transition: background 0.12s;
}
.notice-option i::after {
  content: '';
  display: block;
  width: 15px;
  height: 15px;
  border-radius: 50%;
  background: #fff;
  box-shadow: 0 1px 4px #24345733;
  transition: transform 0.12s;
}
.notice-option[aria-checked='true'] i {
  background: var(--brand);
}
.notice-option[aria-checked='true'] i::after {
  transform: translateX(14px);
}
.release-info {
  background: var(--tint);
  border-radius: 13px;
  gap: 12px;
  padding: 14px;
  margin: 6px 0 14px;
}
.release-info .newer {
  color: var(--good);
}
.release-info .warn {
  color: var(--warn);
}
.notice-tools button {
  color: var(--accent);
  padding: 3px;
  font-size: 13px;
  gap: 6px;
}
.notice-tools svg,
.setting-tabs svg {
  width: 16px;
  height: 16px;
}
@media (max-height: 650px) {
  .notice-option {
    padding: 9px 2px;
  }
  .setting-tabs {
    margin: 12px 0 4px;
  }
  .release-info {
    padding: 10px 12px;
    margin: 4px 0 9px;
  }
  .actions {
    margin-top: 14px;
  }
}
</style>
