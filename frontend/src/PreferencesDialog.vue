<script setup lang="ts">
import { t, locale } from './i18n';
import { onBeforeUnmount, onMounted, ref, computed } from 'vue';
import {
  Bell,
  BellRing,
  CloudCheck,
  ExternalLink,
  Moon,
  Palette,
  Power,
  RefreshCw,
  Settings2,
  KeyRound,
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
  remembered?: boolean;
  canRemember?: boolean;
  online?: boolean;
  policy: State['channelPolicy'];
}>();
const emit = defineEmits<{
  close: [];
  general: [];
  remember: [enabled: boolean];
  save: [prefs: Notifications];
  check: [action: 'notification_test' | 'open_releases' | 'check_update'];
  refreshed: [update: ReleaseInfo];
}>();
const night = defineModel<boolean>('night', { required: true });
const limit = defineModel<number>('limit', { required: true });
const channels = defineModel<number>('channels', { required: true });
const alerts = ref(false);
type Startup = {
  backend: 'off' | 'systemd' | 'xdg' | 'external' | 'portable' | 'demo';
  enabled?: boolean;
};
const startup = ref<Startup>();
const changing = ref(false);
const startupError = ref(false);
const startupDetail = computed(() => {
  if (startupError.value) return t('自启动设置未完成，请重试');
  switch (startup.value?.backend) {
    case 'external':
      return t('由其他启动项管理');
    case 'portable':
      return t('安装 PineDock 后可用');
    case 'demo':
      return t('演示模式下不可用');
    default:
      return t('登录桌面后在后台运行');
  }
});
async function loadStartup(enabled?: boolean) {
  if (changing.value) return;
  changing.value = true;
  startupError.value = false;
  try {
    startup.value = await command<Startup>('autostart', enabled === undefined ? {} : { enabled });
  } catch {
    // Re-read the registration after a failed change. The preference belongs
    // to the desktop session and can be modified outside this process.
    startupError.value = true;
    if (enabled === undefined) {
      startup.value = undefined;
    } else {
      try {
        startup.value = await command<Startup>('autostart');
      } catch {
        startup.value = undefined;
      }
    }
  } finally {
    changing.value = false;
  }
}
function readStartup() {
  if (!alerts.value) void loadStartup();
}
onMounted(() => {
  readStartup();
  window.addEventListener('focus', readStartup);
});
onBeforeUnmount(() => window.removeEventListener('focus', readStartup));
const draft = ref({ ...props.notifications });
const rows = computed(
  () =>
    [
      {
        key: 'alerts',
        icon: ShieldAlert,
        title: t('任务暂停与冲突'),
      },
      {
        key: 'summary',
        icon: CloudCheck,
        title: t('传输摘要'),
      },
      {
        key: 'updates',
        icon: RefreshCw,
        title: t('每日检查更新'),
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
  else readStartup();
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
      <div class="number-option">
        <label for="cache-limit">{{ t('缓存上限（GiB）') }}</label>
        <input
          id="cache-limit"
          aria-describedby="cache-usage"
          v-model.number="limit"
          type="number"
          step="any"
          :min="1 / 1024 ** 3"
          max="1048576"
          required
        />
        <p id="cache-usage">
          {{ t('所有空间') }} {{ bytes(stats.total ?? stats.used) }} {{ t('· 当前空间') }}
          {{ bytes(stats.used) }} {{ t('· 已固定') }}
          {{ bytes(stats.pinned) }}
        </p>
      </div>
      <div class="number-option">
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
          <template
            v-if="Number.isInteger(channels) && channels >= policy.min && channels <= policy.max"
          >
            {{
              t(
                '共享上限 · 并发传输 {0} 个文件 · 目录预留 {1} 个连接',
                channels - policy.reserved,
                policy.reserved,
              )
            }}
            <span class="pool-status" v-if="activeChannels && activeChannels !== channels">{{
              t('当前 {0} · 重连后生效', activeChannels)
            }}</span>
          </template>
          <span v-else class="pool-status">{{ t('常规连接数应在 3 到 16 之间。') }}</span>
        </p>
      </div>
      <button
        type="button"
        class="notice-option startup-option"
        role="switch"
        :aria-label="t('开机自启动')"
        :aria-checked="!!startup?.enabled"
        :aria-busy="changing"
        aria-describedby="startup-detail"
        :disabled="!!busy || changing || (startup?.enabled === undefined && !startupError)"
        @click="loadStartup(startup?.enabled === undefined ? undefined : !startup.enabled)"
      >
        <Power />
        <span>
          <b>{{ t('开机自启动') }}</b>
          <small id="startup-detail" aria-live="polite" :class="{ warn: startupError }">{{
            startupDetail
          }}</small>
        </span>
        <i v-if="startup?.enabled !== undefined" aria-hidden="true"></i>
        <RefreshCw v-else-if="startupError" aria-hidden="true" />
      </button>
      <button
        v-if="online || remembered"
        type="button"
        role="switch"
        :aria-checked="!!remembered"
        :aria-label="t('保持登录')"
        :disabled="!!busy || (!remembered && !canRemember)"
        class="notice-option"
        @click="emit('remember', !remembered)"
      >
        <KeyRound />
        <span
          ><b>{{ t('保持登录') }}</b
          ><small>{{
            canRemember ? t('登录会话保存在系统密钥环') : t('请安装 libsecret 的 secret-tool')
          }}</small></span
        >
        <i aria-hidden="true"></i>
      </button>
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
          ><b>{{ row.title }}</b></span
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
.number-option {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 106px;
  align-items: center;
  gap: 3px 16px;
  padding: 12px 0;
  border-bottom: 1px solid var(--line);
}
.number-option label {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  color: var(--fg);
}
.number-option input {
  grid-area: 1 / 2 / 3;
  min-width: 0;
  margin: 0;
}
.number-option p {
  margin: 0;
  font-size: 12px;
  line-height: 1.5;
}
.preferences .pref {
  margin: 14px 0;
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
form:last-child .notice-option:nth-child(3) {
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
.release-info .warn,
.startup-option .warn {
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
@media (max-width: 440px) {
  .number-option {
    grid-template-columns: minmax(0, 1fr) 94px;
    gap: 6px 10px;
  }
  .number-option input {
    grid-row: 1;
    padding-inline: 8px;
  }
  .number-option p {
    grid-column: 1 / -1;
  }
  .setting-tabs,
  .notice-tools,
  .release-info,
  .channel-title {
    flex-wrap: wrap;
    gap: 8px;
  }
  .setting-tabs button {
    flex: 1 1 auto;
    min-width: 0;
    height: auto;
    min-height: 34px;
    white-space: normal;
    padding: 5px 8px;
  }
  .notice-option i {
    flex: none;
  }
  .notice-option span,
  .release-info > div {
    min-width: 0;
  }
  .preferences small,
  .notice-tools button {
    white-space: normal;
  }
}
@media (max-width: 320px) {
  .notice-option svg {
    display: none;
  }
}
</style>
