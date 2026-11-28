# Alchemy — 确定性实时像素物理沙盒 Roguelite

从零实现的 Noita 风格像素物理游戏。**没有使用任何物理引擎或游戏引擎**：元胞物理、热传导（AVX2 SIMD）、电流、燃烧/相变/腐蚀、实体碰撞、敌人 AI、地下城生成、渲染、录像回放全部在本仓库内实现。外部依赖只有：

| crate | 用途 |
|---|---|
| `minifb` | 开窗口 + 键鼠输入 + 显示 CPU 帧缓冲（图形/输入库） |
| `rayon` | 线程池（多线程调度） |
| `gif` | 写演示 GIF |

物理全部在 CPU 上计算，没有 GPU compute / shader；渲染也是 CPU 软件渲染。

![physics demo](docs/demo.gif)

*`docs/demo.gif`：火在油池和木屋中蔓延 → 浇水熄灭并产生蒸汽 ｜ 酸雨溶解岩石和金属（玄武岩几乎不溶）｜ 岩浆注入水池 → 黑曜石沉底 + 蒸汽上升并在顶棚冷凝 ｜ 电池通电 → 金属导线 → 火把被焦耳热点燃 → 点燃火药并爆炸，同时导电的水坑被加热沸腾。*

![gameplay](docs/gameplay.gif)

*`docs/gameplay.gif`：脚本 bot 在第 3 → 4 层实战，包括施法、挖掘、敌人追踪/攻击/逃跑和层间传送。`docs/layers.gif` 是同一 seed 下 5 层地下城的总览。*

---

## 快速开始

```bash
cargo build --release
./target/release/alchemy                 # 开始游戏（默认 seed 20261128）
./target/release/alchemy --seed 42       # 指定 seed
./run_tests.sh                           # 一键运行全部验收测试
./target/release/demo                    # 重新生成 docs/*.gif
```

### 操作

| 输入 | 作用 |
|---|---|
| `A` / `D` | 左右移动 |
| `W` / 空格 | 悬浮飞行（消耗 LV 条，落地回复） |
| `S` | 加速下落 |
| 鼠标左键 | 朝鼠标方向施法 |
| `1` `2` `3` `4` | 切换法术：火球 / 水弹 / 酸液 / 电火花 |
| 鼠标右键 或 `E` | 挖掘鼠标处（半径 4，射程 48 px；硬度 ≤ 100 的材质可挖） |
| `F5` | 保存录像到 `replays/` |
| `R` | 死亡/通关后重开 |
| `Esc` | 退出（自动把录像存到 `replays/last.alr`） |

**录像回放**：`alchemy --replay replays/last.alr [--seek 1200]`。空格暂停，`←/→` 跳 ±1 秒，`↑/↓` 跳 ±10 秒，`Home` 回到开头。`alchemy --verify-replay FILE` 会无窗口地重算录像，并打印最终状态哈希。

### 玩法

- 地图 512×512 像素，共 5 层地下城。走进紫色传送门进入下一层，第 5 层是 Boss「The Crucible」的竞技场，击败它后传送门才会开启。
- 宝箱随机给 +25 最大生命 / +30 最大法力 / 回满血。
- 敌人有 Slime、Bat、Mage（远程火球）、Golem 和 Boss（三种弹幕循环；低血量时撤退回血并召唤蝙蝠）。
- 环境伤害完全由像素属性决定：温度 > 80°C、腐蚀性、电荷都会伤人。所以火、熔岩、酸池、通电的水对玩家和敌人一视同仁。

---

## 验收测试结果

`./run_tests.sh` 的实测输出。机器为 Intel i5-14400（10C/16T），Linux 7.0，release 构建。

| 测试 | 要求 | 结果 |
|---|---|---|
| `test_perf` | 512×512 满网格 + 5000 活跃像素 + 20 敌人，1000 帧 p99 < 8 ms | **p99 = 1.13 ms**（p50 0.52 ms，最大 2.7 ms）；活跃像素平均 6722 / 最少 5447；平均 224/256 个 chunk 处于唤醒状态 |
| └ 单线程参考 | — | 同场景单线程 p99 = 2.2 ms |
| `test_perf_worst_case_all_chunks_awake` | 额外：每帧强制唤醒全部 256 个 chunk | p99 ≈ 1.4–1.7 ms（多次运行） |
| `test_perf_1024` | 可选的 1024×1024 地图 | 约 22 000 活跃像素，**p99 = 2.4 ms** |
| `test_determinism` | 同 seed + 同输入流，逐帧哈希一致 | 900 帧 × 6 次运行全部一致：重复运行、录像文件往返、1 线程、3 线程、标量热核（vs AVX2）；`seek` 到任意 tick（前跳/后跳）哈希一致 |
| `test_determinism_chaos_sandbox` | 额外：全材质混战 + 爆炸 + 电击 | 600 帧，16 线程与 2 线程一致 |
| `test_reactions_oil_fire` | 100 油 + 1 火，N 帧后火覆盖 > 80 px | N=120，峰值 **156 px**（第 53 帧），100/100 的油都被点燃 |
| `test_reactions_lava_water` | 水 + 熔岩 → 黑曜石 | 第 12 帧出现黑曜石，300 帧时共 116 px；蒸汽峰值 498 px |
| `test_reactions_acid_rock` | 酸 + 岩石，岩石减少 ≥ 50% | 第 39 帧减少 50%，600 帧时 400 → 0 |
| `test_reactions_sand_piles_and_liquid_fills` | 沙堆积 / 水填充 | 500 粒沙形成宽 45、高 22 的沙堆，无悬空沙粒；倒入的水铺满水盆，各列水位只差 9..10 |
| `test_reactions_fire_water_steam_condense` | 火遇水熄灭 + 蒸汽；蒸汽上升冷凝 | 燃烧像素 1506 → 0，蒸汽峰值 1116；蒸汽质心 60 帧内上升 38 px，最终 1197 个蒸汽像素全部变回水 |
| `test_reactions_lava_cools_to_rock` | 熔岩冷却为岩石 | 777 px 熔岩全部变成岩石（空气中缓慢冷却，不会生成黑曜石） |
| `test_reactions_electricity_lights_torch` | 电沿金属链传导点燃火把 | 160 px 导线末端电荷 95，第 177 帧火把点燃；对照组（无电池）不点燃 |
| `test_reactions_are_property_derived` | 反应不得硬编码材质对 | 扫描 `world.rs` 中 662 行模拟代码，除空气 `EMPTY` 外不出现任何材质 id |
| `test_dungeon` | 同 seed 的 5 层逐格一致且连通 | 4 个 seed × 5 层：布局与像素完全一致；tile BFS 覆盖全部地面；像素 BFS 从出生点能到达传送门、宝箱、所有敌人/Boss 和每个房间 |
| `test_playable` | 开窗口用 WASD + 鼠标操作，> 55 fps | 窗口运行 10 s：**稳定 60.0 fps**，帧时间 p99 16.67 ms（受 60 Hz 帧率上限约束），模拟 p99 约 2 ms；所有按键位都用到（0x07ff）。随后无窗口重算录像，哈希与现场一致 |
| 录像复核（`run_tests.sh`） | 额外：窗口实时会话的录像 | 无窗口重算 `replays/last.alr` 的最终哈希与现场会话一致（`ae798ef32f8f1645`） |
| `test_enemy_ai_states` | 敌人追踪、攻击、HP 低时逃跑 | 观察到 Idle → Chase → Attack（近战命中玩家）→ Flee 的完整状态转换 |
| `test_boss_fight_and_victory` | 额外：通关路径 | 法术击杀 Boss（700 HP）→ 传送门开启 → 进入后状态为 Won |
| `test_game_layers_boot` | 额外 | 5 层均可从 seed 启动并由 bot 游玩 |
| `heat::simd_matches_scalar` | 单元测试 | AVX2 热核与标量核在随机数据上逐位一致 |

关于测试口径：

- **满网格**：512×512 的每个格子都由模拟管理（无空洞的数组，所有 256 个 chunk 都被覆盖），其中约 49% 是固体/液体地形。剩下的洞穴空间中，测试每帧补充新粒子（沙、水、油、火、蒸汽、烟、酸），使「本帧移动或发生状态变化的像素」保持在 5000 以上。计时只算 `Game::step()`，包含玩家、20 个敌人的 AI/寻路和整个世界的物理更新。
- **test_playable**：真窗口、真渲染、真 60 Hz 帧率节拍。键鼠输入由内置 bot 生成：先用一段脚本把 W/A/S/D、4 种法术、鼠标扫射和挖掘都按一遍，然后 bot 按地下城路径自动游玩。输入与人类操作走同一条 `Input` 通道，但不是 OS 级合成事件。没有显示器时可以用 `xvfb-run ./run_tests.sh`，或用 `./run_tests.sh --no-window` 跳过该项。

---

## 材质属性表（21 种）

下表由 `demo --materials` 从源码 `src/material.rs` 直接生成。0..255 的属性已归一化为 0..1。

| # | material | phase | density | flammability | ignite °C | conductivity | solubility | corrosive | melt °C → | freeze °C → | viscosity | volatility | thermal k | hardness |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | Air | Empty | 1 | - | - | - | - | - | - | - | - | - | 6 | 0 |
| 1 | Bedrock | Solid | 3000 | - | - | - | - | - | - | - | - | - | 30 | 255 |
| 2 | Stone | Solid | 2600 | - | - | - | 0.59 | - | 1500 → Lava | - | - | - | 40 | 90 |
| 3 | Dirt | Solid | 1300 | - | - | - | 0.78 | - | 1400 → Lava | - | - | - | 25 | 20 |
| 4 | Sand | Powder | 1600 | - | - | - | 0.47 | - | 1600 → Lava | - | 0.35 | - | 30 | 10 |
| 5 | Water | Liquid | 1000 | - | - | 0.43 | - | - | 100 → Steam | -1 → Ice | - | 0.00 | 255 | 0 |
| 6 | Oil | Liquid | 800 | 0.90 | 180 | - | - | - | - | - | 0.24 | - | 140 | 0 |
| 7 | Lava | Liquid | 2600 | - | - | 0.16 | - | - | - | 850 → Stone (quench >45°/tick → Obsidian) | 0.78 | - | 110 | 0 |
| 8 | Fire | Gas | 0 | - | - | - | - | - | - | 260 → Smoke | - | - | 255 | 0 |
| 9 | Steam | Gas | 0 | - | - | - | - | - | - | 70 → Water | - | 0.84 | 50 | 0 |
| 10 | Smoke | Gas | 0 | - | - | - | - | - | - | - | - | 0.02 | 20 | 0 |
| 11 | Wood | Solid | 600 | 0.27 | 260 | - | 0.35 | - | - | - | - | - | 70 | 40 |
| 12 | Metal | Solid | 7800 | - | - | 1.00 | 0.27 | - | 1450 → Lava | - | - | - | 200 | 160 |
| 13 | Acid | Liquid | 1100 | - | - | 0.55 | - | 0.27 | 220 → Smoke | - | 0.08 | - | 120 | 0 |
| 14 | Obsidian | Powder | 2400 | - | - | - | 0.02 | - | 1700 → Lava | - | 0.78 | - | 35 | 120 |
| 15 | Ice | Solid | 900 | - | - | - | 0.12 | - | 1 → Water | - | - | - | 120 | 30 |
| 16 | Ash | Powder | 500 | - | - | - | 0.86 | - | - | - | 0.16 | - | 20 | 5 |
| 17 | Torch | Solid | 700 | 1.00 | 110 | 0.05 | 0.24 | - | - | - | - | - | 20 | 40 |
| 18 | Battery | Solid | 5000 | - | - | 1.00 | 0.08 | - | - | - | - | - | 60 | 180 |
| 19 | Gunpowder | Powder | 1200 | 1.00 | 150 | - | 0.63 | - | - | - | 0.24 | - | 60 | 5 |
| 20 | Basalt | Solid | 2900 | - | - | - | 0.03 | - | 1600 → Lava | - | - | - | 35 | 200 |

字段说明：

- 「熔点」是**向上**的相变温度（熔化或沸腾），「凝固点」是**向下**的相变温度（凝固或冷凝）。表中未列出的字段还有：
  - 燃烧：`burn_heat`、`burn_temp`、`fuel`、`burn_rate`、`burn_into`、`residue`、`flame`、`explosive`
  - 其他：`charge_emit`（电源）、`dissolve_into`、`quench_rate`、`ambient_loss`、`spawn_temp`、寿命区间
- 粉末的 viscosity 解释为**摩擦**（决定休止角）；液体的 viscosity 是流动阻力。
- 气体的 volatility 表示消散概率，同时也降低冷凝概率：越易挥发的气体越能飘得远。

## 反应推导逻辑（无 if-else 材质对）

每个像素每 tick 只读取**自身和邻居的属性**。材质 id 只作为查表下标，或作为表里「变成什么」的产物字段出现。`src/world.rs` 从 `BEGIN-REACTION-CODE` 到 `END-REACTION-CODE` 之间的模拟代码中，除空气 `EMPTY` 外不出现任何具体材质，测试 `test_reactions_are_property_derived` 会强制检查这一点。规则如下（`Ctx::update`）：

| 规则 | 条件（只看属性） | 结果 |
|---|---|---|
| 老化 | `life_max > 0` | 寿命耗尽 → `decay_into`（火焰熄灭、烟消散） |
| 熔化/沸腾 | `T ≥ melt_point` | → `melt_into`（冰→水，水→蒸汽，岩石→熔岩） |
| 凝固/冷凝 | `T ≤ freeze_point`，概率 `1 − volatility` | 若本 tick 降温量 ≥ `quench_rate` → `quench_into`，否则 → `freeze_into` |
| 接触点火 | 本格 `T ≥ 邻居.ignite_temp` 且 `邻居.flammability > 0` | 以 `邻居.flammability` 的概率点燃邻居（规格里的 `heat > ignite_threshold(material)`） |
| 自燃 | `T ≥ ignite_temp` | 以 `flammability` 的概率开始燃烧 |
| 燃烧 | 处于燃烧状态 | 每 tick 升温 `burn_heat`（上限 `burn_temp`），以 `burn_rate` 的概率消耗燃料，以 `flammability` 的概率向空位喷出 `flame`；燃料耗尽 → `burn_into` 或 `residue`；`explosive > 0` 时爆炸 |
| 熄灭 | 燃烧中 `T < ignite_temp − 40` | 热量被带走（例如被水吸收），燃烧停止 |
| 腐蚀 | `corrosiveness > 0`，邻居 `solubility > 0` | 以 `corrosiveness × solubility` 的概率把邻居变成 `dissolve_into`；溶剂按 `fuel` 容量被消耗 |
| 挥发 | 气体，`volatility > 0`，且没有冷凝产物 | 以 `volatility` 的概率消散 |
| 运动 | `phase` + `density` | 粉末下落并沿对角线滑落（摩擦 = viscosity）；液体下落、对角流动、横向扩散（距离由 viscosity 决定）；气体上浮并漂移。能否置换由 `can_displace(a, b)` 判断：重物置换比它轻的流体，气体置换比它重的流体 |

**热**（`src/heat.rs`）：显式 Jacobi 扩散 `dT = k[a]·Σ k[n]·(T[n] − T[a]) >> 19  +  (20 − T[a])·ambient_loss[a] >> 12`。空气的 `thermal_k` 很低、`ambient_loss` 很高，所以它是一个缓慢的散热器。

**电**：同样是 Jacobi 步进。导体的电荷 = max(电源 `charge_emit`, 邻居最大电荷 − 压降)，其中压降 = `1 + (1 − conductivity) × 31`。焦耳热 = 电荷 × (1 − conductivity)。所以金属几乎不发热；火把（conductivity 0.05）像灯丝一样被加热到 110°C 点燃；水在通电后会慢慢沸腾。

于是规格里的涌现行为都只是上面规则的组合：

- **油 + 火**：火焰 950°C ≥ 油的 ignite_temp 180 → 接触点火 → 燃烧的油喷出火焰并加热邻居 → 链式蔓延。
- **火遇水熄灭 + 蒸汽**：水的 `thermal_k = 255`，从火焰和燃烧物中大量吸热。火焰降到 260°C（凝固点）以下变成烟，燃烧物降到 ignite − 40 以下熄灭；水升到 100°C 以上 → 蒸汽。
- **蒸汽上升冷凝**：蒸汽密度 0 < 空气 → 上浮；向环境散热降到 70°C 以下后，以 `1 − volatility` 的概率冷凝成水并下落。
- **水 + 熔岩 → 黑曜石 + 蒸汽**：与水接触时熔岩单 tick 降温 > 45°（quench_rate）→ 淬火成黑曜石（致密颗粒，沉入水底）；被加热的水沸腾成蒸汽。
- **熔岩冷却为岩石**：熔岩在空气或岩石上缓慢降温（< 45°/tick）→ 凝固成岩石。
- **酸溶解岩石/金属**：概率 = corrosiveness × solubility。石头 0.59、金属 0.27、玄武岩 0.03，溶解快慢的差异来自同一条规则。
- **电点燃火把**：电池 → 金属（压降 1/px）→ 火把被焦耳加热 → 自燃。

## 空间加速：活跃 chunk + 脏矩形

- 世界划分为 32×32 的 chunk（512² 共 256 个）。每个 chunk 有两个脏矩形：`cur`（本 tick 要处理的区域）和 `next`（下一 tick 要处理的区域）。
- 一个像素移动或状态改变时，会把 `(x±1, y±1)` 写入 `next` 中对应的 chunk（跨边界时最多 4 个 chunk）。仍有事可做但这一 tick 没动的像素（正在燃烧、悬空等待、被酸接触等）只保持自身唤醒。
- 单元更新**只遍历唤醒 chunk 的脏矩形**，休眠区域的开销为零，任何地方都不做全网格扫描。静止的沙堆、水面和岩壁会自动休眠，`stats.scanned_cells` 可以直接看到这一点：perf 场景平均每帧只扫描约 16 万个格子，安静的地下城每帧只扫描几千个。
- 热传导只处理「上一 tick 温度有变化」或「有脏矩形」的 chunk。温度变化会唤醒变化所在行，并在触及边界时把热量传播标记扩散给相邻 chunk。电流同理，只处理带电 chunk 及其邻居。
- 每个 chunk 任务把自己的唤醒信息写进本地 3×3 数组，最后顺序合并。合并不用原子操作，结果与线程调度无关。
- 敌人寻路用 8 px 粗网格上的 BFS 距离场（以玩家为源，半径 70 格），每 8 tick、且只在有敌人处于追击/逃跑状态时才重算。

## SIMD 用法

`src/heat.rs` 的热扩散内核每次处理 8 个格子：

1. `_mm_loadl_epi64` 读入 8 个材质字节。
2. 用 **`pshufb`**（`_mm_shuffle_epi8`）分别查两张 16 项的系数表，再用 `blendv` 按 bit4 合并，从而在寄存器里完成 32 种材质的 `thermal_k` / `ambient_loss` 查表。
3. `_mm256_cvtepu8_epi32` / `_mm256_cvtepi16_epi32` 把系数和温度扩展为 i32 lane。
4. 用 `mullo_epi32`、`srai_epi32`、`min/max` 完成 5 点模板、环境散热和钳位。
5. `packs_epi32` 加 `permute4x64` 打包回 i16。

内核在运行时用 `is_x86_feature_detected!("avx2")` 选择，标量版本作为回退。全程是整数运算，算术右移即向下取整，因此两条路径**逐位一致**：单元测试直接对比，`test_determinism` 还会用强制标量内核整局重放。

## 线程模型与确定性

每个 tick 的流程（`World::step`）：

1. **热**（并行）：每个 chunk 读前缓冲、写后缓冲，然后并行提交。各 chunk 互不依赖，与执行顺序无关。
2. **电**（并行）：做法同上。
3. **单元更新**，分 4 个棋盘格 pass：`(cx&1, cy&1) = (0,0), (1,0), (0,1), (1,1)`。同一 pass 的 chunk 由 rayon 并行处理。像素每 tick 最多移动或读取 `MAX_MOVE = 14 < 16` px，而同一 pass 的两个 chunk 至少相隔一个 chunk（64 px），各自的影响区间 `[-14, 46)` 不会重叠，因此**无数据竞争**，结果也与哪个线程处理了哪个 chunk 无关。
4. **随机数**是无状态哈希 `mix64(seed, tick, x, y, salt)`，不依赖遍历顺序。
5. chunk 任务返回的唤醒信息和爆炸事件按 chunk 序号顺序合并；爆炸在所有 pass 结束后按顺序执行。
6. 实体（玩家、敌人、弹道）单线程按固定顺序更新，用 IEEE f32 计算（Rust 默认不做 FMA 收缩）。

所以「seed + 输入流」唯一决定整局游戏。`Game::hash()` 覆盖每个像素的材质、温度、寿命、标志、电荷、速度，以及所有实体状态。实测 16 线程、3 线程、1 线程的结果逐帧一致。

**回放**（`src/replay.rs`）：录像 = `seed` + 每 tick 6 字节输入（按键位、鼠标世界坐标）。`ReplayPlayer::seek(t)` 从不晚于 t 的最近关键帧（完整 `Game` 克隆，默认每 300 tick 一个，最多保留 64 个，超出时自动加倍间隔）开始重算到 t，支持向前和向后跳转。

## 地下城生成

`src/dungeon.rs`，完全由 `(seed, layer)` 决定：

1. 在 64×64 的 tile 网格（每 tile 8 px）上随机放置不重叠的房间，第 5 层额外放一个 26×14 的 Boss 竞技场。
2. 以房间中心建 **Prim 最小生成树**，再加约 30% 的回环边。
3. 雕刻 3 tile 宽的 L 形走廊。
4. 出口取距入口 BFS 距离最远的房间（第 5 层固定为 Boss 房）。
5. 每层有材质主题：泥土、冰、油与火药、熔岩、玄武岩加酸。房间装饰包括水/油/熔岩/酸池、沙堆、木脚手架、导线神龛（金属链 + 火把，用电火花法术点亮）、火药堆和冰块。
6. 光栅化时用值噪声侵蚀墙壁边缘。侵蚀只删墙不加墙，因此不会破坏连通性。
7. **生成即验证**：光栅化后做像素级 BFS。如果某个装饰（例如冰块落在地板门洞上）堵住了通路，就按阻塞程度从高到低去掉装饰，直到传送门、宝箱、敌人和所有房间都可达。这个过程是确定性的，且一定会终止，因为不带装饰的布局在构造上就是连通的。

**敌人 AI**（`src/game.rs`）是一个状态机：

- `Idle`：游荡。视距内且 Bresenham 视线可见时转入 `Chase`。
- `Chase`：沿 BFS 距离场下降方向移动；走路的敌人遇墙或路径向上时会跳；远程敌人会保持距离。
- `Attack`：近战带冷却；远程发射火球；Boss 在扇形火球、酸雨、电火花三种模式间循环。
- `Flee`：HP 低于 `flee_frac` 时沿距离场**上升**方向逃离，同时缓慢回血；回到 60% 后重新追击。Boss 逃跑时还会召唤蝙蝠。
- 视线丢失 300 tick 后回到 `Idle`。

---

## 代码结构

```
src/material.rs   材质属性表 + 由密度/相态推导的置换规则
src/world.rs      像素存储、chunk 脏矩形、热/电 Jacobi pass、4-pass 棋盘并行元胞更新、反应规则
src/heat.rs       热扩散内核（AVX2 pshufb 查表 + 标量回退）
src/rng.rs        无状态位置哈希 RNG + SplitMix64
src/game.rs       玩家/敌人/弹道/宝箱/传送门、碰撞、环境伤害、AI、距离场寻路、状态哈希
src/dungeon.rs    5 层地下城生成、光栅化、tile BFS / 像素 BFS
src/replay.rs     录像格式、关键帧 seek
src/render.rs     CPU 渲染（rayon 按行并行）、3×5 像素字体、HUD
src/bot.rs        确定性脚本玩家（autotest、演示、确定性测试共用）
src/bin/alchemy.rs  游戏窗口 / 回放查看器 / --autotest / --verify-replay
src/bin/demo.rs     生成 docs/*.gif，--materials 输出属性表
tests/acceptance.rs 全部验收测试
run_tests.sh        一键测试入口
```

## 已知取舍

- 演示素材只有 GIF（环境里没有 ffmpeg），`docs/demo.gif` 约 13 MB，`docs/gameplay.gif` 约 14 MB。
- 液体不模拟压力，连通器两侧不会自动等高，只能填平同一个容器；这和多数元胞自动机沙盒（包括 Noita）一致。
- 确定性的范围是「同一二进制 + 同一硬件」。实体用 f32 计算，跨 CPU 架构不做保证；像素物理全部是整数运算，原则上可以跨平台一致。
- 固体是静态的，不做 Noita 那种刚体碎块。淬火产生的黑曜石设计成会下沉的颗粒，以免悬空。
