import { type CSSProperties, type ReactNode, useEffect, useMemo, useState } from 'react'
import { useShallow } from 'zustand/react/shallow'
import { formatTripDistance, formatTripTime } from '../../shared/format'
import type { PlannedRoute, RouteAction, RouteAnswer } from '../../shared/host'
import { useKeyboard } from '../keyboard/store'
import { useLive } from '../state/store'
import { type Strings, useText } from '../state/text'
import { placesAhead } from './alongRoute'
import { liveRouteProgress, showOfferedRoutes, showTraffic } from './liveMap'
import { useMapScale } from './mapData'
import { PlaceBadge } from './PlaceBadge'
import {
  type Destination,
  type DestinationKind,
  distanceTo,
  nameOf,
  nearestOfKind,
  ownGarages,
  searchPlaces,
  usePlaces,
} from './places'
import { toLngLat } from './projection'
import { useRecents } from './recents'
import { askDetours, changeRoute, followRoute, planRoutes } from './routeChange'
import { corridorOf, trafficAlong } from './traffic'
import { setRouteCorridor, useTruckersMp } from './truckersmp'

/** 目的地面板：掛在地圖搜尋欄下方，負責「找地方」與「改路線」兩件事。 */

/** 經緯度一對：[lng, lat]。 */
type LngLat = [number, number]

/** 「找附近」格子顯示的分類，次序固定，不隨語言或資料變動。 */
const NEARBY_KINDS: DestinationKind[] = ['fuel', 'parking', 'service', 'hotel', 'company', 'dealer', 'ferry', 'city']

/** 沿路線清單最多列多少個停靠點，免得清單長到滑不完。 */
const ALONG_LIMIT = 40

/** 位置吸附粒度（米）：距離不逐米刷新，駛出這一格清單才重算。 */
const POSITION_STEP = 250

const snapToStep = (value: number) => Math.round(value / POSITION_STEP) * POSITION_STEP

/** 貨車目前位置（經緯度，經吸附取整）；沒有遙測資料時為 null。 */
function useTruckPosition(): LngLat | null {
  const snapped = useLive(
    useShallow((state) => {
      const telemetry = state.telemetry
      if (!telemetry) return null
      return [snapToStep(telemetry.x), snapToStep(telemetry.z)]
    }),
  )
  return snapped ? toLngLat(snapped[0], snapped[1]) : null
}

/** 任務／路線旗標：有任務時目的地屬於任務、只能加停靠點；有路線無任務時可結束路線。 */
function useRouteFlags(): { onJob: boolean; hasRoute: boolean } {
  return useLive(useShallow((state) => ({ onJob: state.job !== null, hasRoute: state.route !== null })))
}

/** 切換滑動方向：往深一層由右入、退回淺一層由左入，同層換內容不滑動。 */
function useSlideDirection(view: string, depth: number): string {
  const [shown, setShown] = useState({ view, depth, direction: '' })
  if (shown.view !== view) {
    const direction = depth > shown.depth ? 'forward' : depth < shown.depth ? 'back' : ''
    setShown({ view, depth, direction })
  }
  return shown.direction
}

interface DestinationsProps {
  query: string
  /** 搜尋欄 id：選了清單或地點後用它收起鍵盤。 */
  field: string
  /** 路線改好後要顯示的訊息；上層收到隨即關閉面板。 */
  onDone(message: string): void
}

export function Destinations({ query, field, onDone }: DestinationsProps) {
  const text = useText()
  const places = usePlaces()
  const from = useTruckPosition()
  const [openKind, setOpenKind] = useState<DestinationKind | null>(null)
  const [chosen, setChosen] = useState<Destination | null>(null)

  // 有路線時，清單只推介路線前方還未駛過的停靠點，並按沿路距離排序；
  // 貨車位置（from）一變就重新推算，駛過的地點自然掉出清單。
  const hasRoute = useLive((state) => state.route !== null)
  const progress = hasRoute && places ? liveRouteProgress() : null
  const ahead = progress && places ? placesAhead(places, progress.spans, progress.progress) : null
  const alongByPlace = ahead ? new Map(ahead.map((entry) => [entry.place, entry.along])) : undefined

  // 選了東西就收鍵盤：被選的清單或地點卡需要整塊空間。
  const dismissKeyboard = () => useKeyboard.getState().detach(field)
  const choosePlace = (place: Destination) => {
    dismissKeyboard()
    setChosen(place)
  }
  const openNearbyKind = (kind: DestinationKind) => {
    dismissKeyboard()
    setOpenKind(kind)
  }

  const searching = query.trim() !== ''
  const view = chosen ? `place:${chosen.node}` : searching ? 'results' : openKind ? `kind:${openKind}` : 'home'
  const depth = chosen ? 2 : openKind && !searching ? 1 : 0
  const direction = useSlideDirection(view, depth)

  let body: ReactNode
  if (chosen) {
    body = (
      <DetailCard
        place={chosen}
        from={from}
        along={alongByPlace?.get(chosen)}
        onBack={() => setChosen(null)}
        onDone={onDone}
      />
    )
  } else if (places === undefined) {
    body = <Note>{text.destinations.loading}</Note>
  } else if (places === null) {
    body = <Note>{text.destinations.noPlaces}</Note>
  } else if (searching) {
    // 沿路線時搜尋範圍收窄到前方停靠點，排序距離也改用沿路距離。
    const found = alongByPlace
      ? searchPlaces(
          [...alongByPlace.keys()],
          query,
          from,
          text.destinations.kinds,
          (place) => alongByPlace.get(place) ?? 0,
        )
      : searchPlaces(places, query, from, text.destinations.kinds)
    body =
      found.length === 0 ? (
        <Note>{text.destinations.noResults}</Note>
      ) : (
        <PlaceRows places={found} from={from} along={alongByPlace} onChoose={choosePlace} />
      )
  } else if (openKind) {
    const listed = ahead
      ? ahead
          .filter((entry) => entry.place.kind === openKind)
          .map((entry) => entry.place)
          .slice(0, ALONG_LIMIT)
      : nearestOfKind(places, openKind, from)
    body = (
      <>
        <BackButton label={text.destinations.nearby[openKind]} onClick={() => setOpenKind(null)} />
        <PlaceRows places={listed} from={from} along={alongByPlace} onChoose={choosePlace} />
      </>
    )
  } else {
    body = <Overview places={places} from={from} onKind={openNearbyKind} onChoose={choosePlace} onDone={onDone} />
  }

  return (
    <div key={view} className={`destinations-view ${direction}`}>
      {body}
    </div>
  )
}

/** 面板內的提示一行（載入中、無資料、無結果、錯誤）。 */
function Note({ children, error }: { children: ReactNode; error?: boolean }) {
  return <p className={error ? 'destinations-note error' : 'destinations-note'}>{children}</p>
}

/** 返回上一層的按鈕：左箭頭加上一層的名稱，分類清單與地點卡共用。 */
function BackButton({ label, onClick }: { label: ReactNode; onClick(): void }) {
  return (
    <button type="button" className="destinations-back" onClick={onClick}>
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M15 5 8 12l7 7" />
      </svg>
      {label}
    </button>
  )
}

/** 總覽：由上而下是結束路線（適用時）、自己的車庫、附近分類格、最近去過。 */
function Overview({
  places,
  from,
  onKind,
  onChoose,
  onDone,
}: {
  places: Destination[]
  from: LngLat | null
  onKind(kind: DestinationKind): void
  onChoose(place: Destination): void
  onDone(message: string): void
}) {
  const text = useText()
  const ownedGarages = useLive((state) => state.ownedGarages)
  const headquarters = useLive((state) => state.headquarters)
  const recents = useRecents((state) => state.places)
  const { onJob, hasRoute } = useRouteFlags()
  const garages = ownGarages(places, ownedGarages, headquarters)
  const [endProblem, setEndProblem] = useState<string | null>(null)

  const endRoute = async () => {
    const answer = await changeRoute('end')
    if (answer === 'done') onDone(text.destinations.done.end)
    else setEndProblem(answerMessage(answer, text))
  }

  return (
    <>
      {hasRoute && !onJob && (
        <button type="button" className="destinations-end" onClick={endRoute}>
          {text.destinations.endRoute}
        </button>
      )}
      {endProblem && <Note error>{endProblem}</Note>}
      {garages.length > 0 && (
        <section>
          <h3>{text.destinations.favourites}</h3>
          {garages.map((garage) => (
            <PlaceRow
              key={garage.node}
              place={garage}
              title={garage.cityId === headquarters ? text.destinations.headquarters : text.destinations.yourGarage}
              from={from}
              onChoose={onChoose}
            />
          ))}
        </section>
      )}
      <section>
        <h3>{hasRoute ? text.destinations.alongRoute : text.destinations.findNearby}</h3>
        <div className="destinations-nearby">
          {NEARBY_KINDS.map((kind) => {
            const label = text.destinations.nearby[kind]
            return (
              <button key={kind} type="button" onClick={() => onKind(kind)}>
                <PlaceBadge kind={kind} />
                {/* --longest 告訴 css 這格最長的詞有多長，好把字級縮到一行放得下。 */}
                <span style={{ '--longest': longestWord(label ?? '') } as CSSProperties}>{label}</span>
              </button>
            )
          })}
        </div>
      </section>
      {recents.length > 0 && (
        <section>
          <h3>{text.destinations.recents}</h3>
          <PlaceRows places={recents} from={from} onChoose={onChoose} />
        </section>
      )}
    </>
  )
}

/** 沿路線時逐個問主機停靠增時；以節點串成的 key 辨認同一批清單，只問一次。 */
function useDetourSeconds(places: Destination[], onRoute: boolean): Map<Destination, number> {
  const [result, setResult] = useState<{ key: string; seconds: Map<Destination, number> }>({
    key: '',
    seconds: new Map(),
  })
  const key = onRoute ? places.map((place) => place.node).join(',') : ''

  useEffect(() => {
    if (!key) return
    let stillCurrent = true
    askDetours(places.map((place) => place.node)).then((answers) => {
      if (!stillCurrent) return
      const byPlace = new Map<Destination, number>()
      answers.forEach((added, index) => {
        const place = places[index]
        if (place && added !== null && added !== undefined) byPlace.set(place, added)
      })
      setResult({ key, seconds: byPlace })
    })
    return () => {
      stillCurrent = false
    }
    // key 已代表整批地點；同一批地點的新陣列不應觸發重問。
  }, [key])

  return result.key === key ? result.seconds : new Map()
}

/** 一批地點列。 */
function PlaceRows({
  places,
  from,
  along,
  onChoose,
}: {
  places: Destination[]
  from: LngLat | null
  along?: Map<Destination, number>
  onChoose(place: Destination): void
}) {
  const detours = useDetourSeconds(places, along !== undefined)
  return (
    <div className="destinations-list">
      {places.map((place, index) => (
        // 列本身無狀態，以位置作 key 即可（不同地點可能共用同一節點）。
        <PlaceRow
          key={index}
          place={place}
          from={from}
          along={along?.get(place)}
          detour={detours.get(place)}
          onChoose={onChoose}
        />
      ))}
    </div>
  )
}

/** 副標：類別、城市、額外資訊；與主名重複的部分不重覆寫。 */
function subtitleParts(name: string, kindName: string, city: string | undefined, extra?: string | null): string[] {
  const parts = [kindName !== name ? kindName : null, city !== name ? city : null, extra]
  return parts.filter((part): part is string => Boolean(part))
}

/** 直線距離文字，按地圖比例換算成遊戲 GPS 的距離單位。 */
function straightDistanceText(place: Destination, from: LngLat, text: Strings, scale: number, mph: boolean): string {
  return formatTripDistance(distanceTo(place, from) * scale, text.decimal, mph)
}

/** 繞路增時文字，例如「+5 分鐘」；秒數是地圖地面時間，要乘比例並最少顯示一分鐘。 */
function detourLabel(seconds: number, text: Strings, scale: number): string {
  const minutes = Math.max(1, (seconds * scale) / 60)
  return `+${formatTripTime(minutes, text)}`
}

function PlaceRow({
  place,
  title,
  from,
  along,
  detour,
  onChoose,
}: {
  place: Destination
  title?: string // 覆寫顯示名（車庫列用），不給就用地點名字
  from: LngLat | null
  along?: number // 沿路線距離（米），有值即路線模式
  detour?: number // 停靠增時（秒，地圖地面），未知不顯示
  onChoose(place: Destination): void
}) {
  const text = useText()
  const scale = useMapScale()
  const mph = useLive((state) => state.mph)
  const kindName = text.destinations.kinds[place.kind]
  const name = title ?? nameOf(place, kindName)
  const detail = subtitleParts(
    name,
    kindName,
    place.city,
    detour !== undefined ? detourLabel(detour, text, scale) : null,
  )

  return (
    <button type="button" className="destination-row" onClick={() => onChoose(place)}>
      <PlaceBadge kind={place.kind} />
      <span className="destination-text">
        <span className="destination-name">{name}</span>
        {detail.length > 0 && <span className="destination-detail">{detail.join(' · ')}</span>}
      </span>
      {along !== undefined ? (
        <span className="destination-distance">{formatTripDistance(along * scale, text.decimal, mph)}</span>
      ) : (
        from && <span className="destination-distance">{straightDistanceText(place, from, text, scale, mph)}</span>
      )}
    </button>
  )
}

/** 已規劃好、正等玩家挑選的一組路線。 */
interface OfferedRoutes {
  id: number
  routes: PlannedRoute[]
  picked: number
}

/** 方向選擇的狀態：未開始、規劃中、或已有路線可挑。 */
type DirectionsState = OfferedRoutes | 'finding' | null

function asOffered(state: DirectionsState): OfferedRoutes | null {
  return typeof state === 'object' && state !== null ? state : null
}

/** 地點卡：出發先規劃路線給玩家挑、挑好交遊戲跟隨；加停靠點直接請遊戲改。 */
function DetailCard({
  place,
  from,
  along,
  onBack,
  onDone,
}: {
  place: Destination
  from: LngLat | null
  along?: number
  onBack(): void
  onDone(message: string): void
}) {
  const text = useText()
  const scale = useMapScale()
  const mph = useLive((state) => state.mph)
  const remember = useRecents((state) => state.remember)
  const { onJob, hasRoute } = useRouteFlags()
  const offeredLines = useLive((state) => state.offeredLines)
  const playersAlong = useTruckersMp((state) => state.along)

  const [asking, setAsking] = useState(false)
  const [directions, setDirections] = useState<DirectionsState>(null)
  // 失敗訊息帶序號：連按兩次都失敗時，key 改變令訊息重新出現一次。
  const [problem, setProblem] = useState<{ message: string; id: number } | null>(null)

  const offered = asOffered(directions)
  const kindName = text.destinations.kinds[place.kind]
  const name = nameOf(place, kindName)
  const actions: ('go' | 'addStop')[] = onJob ? ['addStop'] : hasRoute ? ['go', 'addStop'] : ['go']

  // 卡關閉時，地圖上預覽的路線、沿途交通與走廊範圍一併清走。
  useEffect(
    () => () => {
      showOfferedRoutes([], null)
      showTraffic([])
      setRouteCorridor(null)
    },
    [],
  )

  const reportProblem = (answer: RouteAnswer) =>
    setProblem((last) => ({ message: answerMessage(answer, text), id: (last?.id ?? 0) + 1 }))

  /** 直接請遊戲改路線（加停靠點，或規劃不到路線時的出發）。 */
  const askGame = async (action: RouteAction) => {
    setAsking(true)
    setProblem(null)
    // 先記下改之前的剩餘距離與時間，之後的差額就是停靠點的代價。
    const before = useLive.getState().telemetry
    const answer = await changeRoute(action, place.node)

    if (answer === 'done' && action === 'addStop' && before && before.navigationDistance > 0) {
      const message = await measureStopCost(place, before, text)
      setAsking(false)
      remember(place)
      onDone(message)
      return
    }

    setAsking(false)
    if (answer === 'done') {
      remember(place)
      onDone(text.destinations.done[action])
    } else {
      reportProblem(answer)
    }
  }

  /** 按「出發」：先規劃路線給玩家挑；一條都規劃不到就退回請遊戲導航。 */
  const offerDirections = async () => {
    setProblem(null)
    setDirections('finding')
    const planned = await planRoutes(place.node, place.also)
    if (planned.routes.length === 0) {
      setDirections(null)
      await askGame('go')
      return
    }
    setDirections({ id: planned.id, routes: planned.routes, picked: 0 })
  }

  const pickRoute = (index: number) =>
    setDirections((current) => {
      const currentOffered = asOffered(current)
      return currentOffered ? { ...currentOffered, picked: index } : current
    })

  // 每條候選路線在地圖上的畫法：主機讀好路面走向後用貼路的線，未讀好前先用節點連線。
  const lines = useMemo(() => {
    if (!offered) return []
    const drawn = offeredLines?.id === offered.id ? offeredLines.lines : []
    return offered.routes.map((route, index) => drawn[index] ?? route.line)
  }, [offered, offeredLines])

  // 候選路線畫上地圖並標出正預覽的一條；在地圖上點線也可改選。
  useEffect(() => {
    if (!offered) return
    showOfferedRoutes(lines, offered.picked, pickRoute)
  }, [offered, lines])

  // TruckersMP：只查正預覽路線走廊內的玩家，換一條就換走廊。
  useEffect(() => {
    if (!offered) return
    setRouteCorridor(corridorOf(lines[offered.picked] ?? []))
  }, [offered, lines])

  useEffect(() => {
    if (!offered) return
    showTraffic(trafficAlong(lines[offered.picked] ?? [], playersAlong))
  }, [offered, lines, playersAlong])

  /** 挑好路線後出發：請遊戲 GPS 跟隨這一條。 */
  const startPicked = async () => {
    if (!offered) return
    setAsking(true)
    setProblem(null)
    const { follows, answer } = await followRoute(offered.id, offered.picked)
    setAsking(false)
    if (follows || answer === 'ownWay') {
      // 已出發：預覽線、交通與走廊都不再需要。
      showOfferedRoutes([], null)
      showTraffic([])
      setRouteCorridor(null)
      remember(place)
      onDone(follows ? text.destinations.done.go : text.destinations.ownWay)
    } else {
      reportProblem(answer as RouteAnswer)
    }
  }

  return (
    <div className="destination-card">
      <BackButton label={text.destinations.back} onClick={onBack} />
      <div className="destination-card-head">
        <PlaceBadge kind={place.kind} />
        <div>
          <h2>{name}</h2>
          <p>{subtitleParts(name, kindName, place.city).join(' · ')}</p>
        </div>
      </div>
      {along !== undefined ? (
        <p className="destination-away">
          {text.destinations.alongTheRoute(formatTripDistance(along * scale, text.decimal, mph))}
        </p>
      ) : (
        from && (
          <p className="destination-away">
            {text.destinations.straightLine(straightDistanceText(place, from, text, scale, mph))}
          </p>
        )
      )}
      {problem && (
        <p key={problem.id} className="destination-problem" role="status">
          {problem.message}
        </p>
      )}
      {directions === 'finding' && <p className="destination-away">{text.destinations.finding}</p>}
      {offered && <DirectionOptions offered={offered} asking={asking} onPick={pickRoute} onStart={startPicked} />}
      {!offered && (
        <div className="destination-actions">
          {actions.map((action, index) => (
            <button
              key={action}
              type="button"
              className={index === 0 ? 'destination-action primary' : 'destination-action'}
              disabled={asking || directions === 'finding'}
              onClick={() => (action === 'go' ? offerDirections() : askGame(action))}
            >
              {text.destinations[action]}
            </button>
          ))}
        </div>
      )}
    </div>
  )
}

/** 方向選擇清單：每條路線一行，顯示預計時間、規劃方式與距離。 */
function DirectionOptions({
  offered,
  asking,
  onPick,
  onStart,
}: {
  offered: OfferedRoutes
  asking: boolean
  onPick(index: number): void
  onStart(): void
}) {
  const text = useText()
  const scale = useMapScale()
  const mph = useLive((state) => state.mph)
  const { routes, picked } = offered
  return (
    <div className="directions">
      {routes.map((route, index) => {
        const isPicked = index === picked
        return (
          <div key={index} className="direction" data-picked={isPicked || undefined}>
            <button type="button" className="direction-pick" onClick={() => onPick(index)}>
              <span className="direction-time">{formatTripTime((route.seconds * scale) / 60, text)}</span>
              <span className="direction-detail">
                {text.destinations.plans[route.plan]} · {formatTripDistance(route.length * scale, text.decimal, mph)}
              </span>
            </button>
            {isPicked && (
              <button type="button" className="direction-go" disabled={asking} onClick={onStart}>
                {text.destinations.go}
              </button>
            )}
          </div>
        )
      })}
    </div>
  )
}

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))

/** 停靠點加入後量度實際增程：等遊戲換新路線，再比前後剩餘距離與時間。 */
async function measureStopCost(
  place: Destination,
  before: { navigationDistance: number; navigationTime: number },
  text: Strings,
): Promise<string> {
  const plainMessage = text.destinations.done.addStop
  const routeBefore = useLive.getState().route
  const deadline = performance.now() + 5000
  while (useLive.getState().route === routeBefore && performance.now() < deadline) {
    await wait(200)
  }
  if (useLive.getState().route === routeBefore) return plainMessage

  await wait(1200)
  const progress = liveRouteProgress()
  if (progress && placesAhead([place], progress.spans, progress.progress).length === 0) {
    return text.destinations.notOnRoute
  }

  const after = useLive.getState().telemetry
  if (!after || after.navigationDistance <= 0) return plainMessage
  const extraMetres = after.navigationDistance - before.navigationDistance
  if (extraMetres <= 0) return plainMessage
  const extraMinutes = (after.navigationTime - before.navigationTime) / 60
  return text.destinations.stopAdds(
    formatTripDistance(extraMetres, text.decimal, useLive.getState().mph),
    formatTripTime(Math.max(1, extraMinutes), text),
  )
}

/** 遊戲回覆翻譯成玩家看得懂的一句；無法歸類的失敗統一說失敗。 */
function answerMessage(answer: RouteAnswer, text: Strings): string {
  const messages: Record<RouteAnswer, string> = {
    done: text.destinations.failed,
    alreadyThere: text.destinations.alreadyThere,
    full: text.destinations.full,
    onJob: text.destinations.onJob,
    unsupported: text.destinations.unsupported,
    noAnswer: text.destinations.noAnswer,
    elevated: text.destinations.elevated,
    noSuchNode: text.destinations.failed,
    unexpected: text.destinations.failed,
  }
  return messages[answer]
}

/** 標籤最長詞的字母數（軟連字號可斷行），供附近格決定字級。 */
function longestWord(label: string): number {
  const lengths = label.split(/[\s\u00ad]+/u).map((word) => Array.from(word).length)
  return Math.max(1, ...lengths)
}
